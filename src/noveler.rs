mod czbooks;
mod hjwzw;
mod novel543;
mod piaotia;
mod qbtr;
mod uukanshu;

use chromiumoxide::Page;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams;
use chromiumoxide::handler::viewport::Viewport;
use futures::StreamExt;
use indicatif::{ProgressBar, ProgressStyle};
use std::fmt::{self, Display};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use thiserror::Error;
use url::Url;
use visdom::types::Elements;

pub(crate) use czbooks::Czbooks;
pub(crate) use hjwzw::Hjwzw;
pub(crate) use novel543::Novel543;
pub(crate) use piaotia::Piaotia;
pub(crate) use qbtr::Qbtr;
pub(crate) use uukanshu::UUkanshu;

#[derive(Error, Debug)]
pub(crate) enum NovelError {
    #[error("{0} can not be found")]
    NotFound(String),
    #[error("parse fail {0}")]
    ParseError(#[from] url::ParseError),
    #[error("{0} can not be a base")]
    CannotBeABase(String),
    #[error("std io fail {0}")]
    StdIOError(#[from] io::Error),
    #[error("visdom fail {0}")]
    VisdomError(#[from] visdom::types::BoxDynError),
    #[error("Regex fail {0}")]
    RegexError(#[from] regex::Error),
    #[error("Browser error: {0}")]
    BrowserError(String),
    #[error("URL {0} not supported")]
    UnsupportedUrl(String),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Book {
    pub(crate) name: String,
    pub(crate) author: String,
}

impl Book {
    /// 作為資料夾與檔名使用：替換各作業系統不允許的字元
    pub(crate) fn dir_name(&self) -> String {
        let name: String = self
            .to_string()
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();
        name.trim_end_matches(['.', ' ']).to_string()
    }
}

impl fmt::Display for Book {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}_{}", self.author, self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chapter {
    pub(crate) order: String,
    pub(crate) title: String,
    pub(crate) text: String,
}

impl Chapter {
    pub(crate) fn content(&self) -> String {
        format!("{}\n\n{}", self.title, self.text)
    }
}

/// 平台下載設定。新增平台只需在 PLATFORMS 加一筆。
pub(crate) struct PlatformConfig {
    pub domain: &'static str,
    pub delay_base_ms: u64, // 基礎延遲毫秒數
    pub factory: fn(&str) -> Result<Arc<dyn Noveler>, NovelError>,
}

/// 所有已支援平台的設定表
pub(crate) static PLATFORMS: &[PlatformConfig] = &[
    PlatformConfig {
        domain: "hjwzw.com",
        delay_base_ms: 1000,
        factory: |url| Ok(Arc::new(Hjwzw::new(url)?)),
    },
    PlatformConfig {
        domain: "piaotia.com",
        delay_base_ms: 2000,
        factory: |url| Ok(Arc::new(Piaotia::new(url)?)),
    },
    PlatformConfig {
        domain: "uukanshu.cc",
        delay_base_ms: 2000,
        factory: |url| Ok(Arc::new(UUkanshu::new(url)?)),
    },
    PlatformConfig {
        domain: "czbooks.net",
        delay_base_ms: 2000,
        factory: |_url| Ok(Arc::new(Czbooks::new()?)),
    },
    PlatformConfig {
        domain: "novel543.com",
        delay_base_ms: 2000,
        factory: |url| Ok(Arc::new(Novel543::new(url)?)),
    },
    PlatformConfig {
        domain: "qbtr.cc",
        delay_base_ms: 1000,
        factory: |url| Ok(Arc::new(Qbtr::new(url)?)),
    },
];

/// 依網域 (含子網域，如 www. / tw.) 尋找支援的平台
pub(crate) fn find_platform(url: &str) -> Option<&'static PlatformConfig> {
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    PLATFORMS.iter().find(|p| {
        host.strip_suffix(p.domain)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    })
}

pub trait Noveler: Display + Sync + Send + 'static {
    fn get_book_info(&self, document: &Elements) -> Result<Book, NovelError>;
    fn get_chapter_urls_sorted(&self, document: &Elements) -> Result<Vec<Url>, NovelError>;

    fn append_urls_with_orders(&self, urls: Vec<Url>) -> Vec<(String, Url)> {
        urls.into_iter()
            .enumerate()
            .map(|(i, url)| (format!("{:05}", i + 1), url))
            .collect()
    }

    fn get_chapter(&self, document: &Elements, order: &str) -> Result<Chapter, NovelError>;
    fn get_next_page(&self, document: &Elements) -> Result<Option<Url>, NovelError>;
    fn process_chapter(&self, chapter: Chapter) -> Chapter;
}

fn file_name(order: &str) -> String {
    format!("{order}.txt")
}

/// 透過單次目錄讀取建立已存在檔案集合，避免在章節多時產生大量磁碟 stat 系統呼叫
async fn remove_url_with_exist_file(
    urls: Vec<(String, Url)>,
    dir: &Path,
) -> Result<Vec<(String, Url)>, NovelError> {
    let mut existing_files = std::collections::HashSet::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if let Ok(name) = entry.file_name().into_string() {
            existing_files.insert(name);
        }
    }

    Ok(urls
        .into_iter()
        .filter(|(order, _)| !existing_files.contains(&file_name(order)))
        .collect())
}

/// 先寫入暫存檔再改名，避免中斷後留下不完整的章節檔被續傳視為已完成
async fn save_chapter(chapter: Chapter, dir: &Path, pb: &ProgressBar) -> Result<(), NovelError> {
    let path = dir.join(file_name(&chapter.order));
    let tmp = path.with_extension("part");
    tokio::fs::write(&tmp, chapter.content()).await?;
    tokio::fs::rename(&tmp, &path).await?;
    pb.inc(1);
    Ok(())
}

/// 單一頁面最多嘗試次數
const MAX_ATTEMPTS: u32 = 3;

/// 使用者對 Cloudflare 提示的回應
#[derive(Debug, Clone, Copy, PartialEq)]
enum UserChoice {
    Retry,
    Skip,
}

fn parse_choice(read_bytes: usize, input: &str) -> UserChoice {
    // 讀到 EOF (非互動環境) 時視為跳過，避免無限迴圈
    if read_bytes == 0 || input.trim().eq_ignore_ascii_case("s") {
        UserChoice::Skip
    } else {
        UserChoice::Retry
    }
}

/// 暫停並提示使用者在實體 Chrome 視窗完成 Cloudflare 驗證
/// 若傳入 ProgressBar，會先暫停進度條渲染以避免終端機畫面錯亂
fn wait_for_user_cf_verification(context_msg: &str, pb: Option<&ProgressBar>) -> UserChoice {
    let prompt_and_wait = || {
        eprintln!("\n🛑 [警告] {context_msg}，可能遇到了 Cloudflare 驗證盾！");
        eprintln!("💡 請切換到跳出的 Chrome 視窗，手動完成點擊驗證。");
        eprintln!("👉 完成後按 [Enter] 重試，或輸入 s 再按 [Enter] 跳過...");

        // 通知 Tokio 排程器此處會短暫阻塞，確保背景 Chrome WebSocket handler 不受影響
        tokio::task::block_in_place(|| {
            let mut input = String::new();
            let read_bytes = io::stdin().read_line(&mut input).unwrap_or(0);
            parse_choice(read_bytes, &input)
        })
    };

    match pb {
        Some(bar) => bar.suspend(prompt_and_wait),
        None => prompt_and_wait(),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DownloadOptions {
    /// 基礎延遲毫秒數
    pub(crate) delay_base_ms: u64,
    /// 只下載目錄的前 N 章 (測試用)
    pub(crate) limit: Option<usize>,
    /// 開啟實體視窗，解析失敗時詢問使用者
    pub(crate) interactive: bool,
}

#[derive(Debug)]
pub(crate) struct DownloadReport {
    pub(crate) dir: PathBuf,
    /// 失敗而未存檔的章節
    pub(crate) failed: Vec<(String, Url)>,
}

/// 互動模式使用固定目錄，保留人工驗證後的 `cf_clearance` Cookie 供後續沿用
fn interactive_profile_dir() -> PathBuf {
    std::env::temp_dir().join("get_novel-interactive-profile")
}

/// 無頭模式每次使用獨立的 profile，多個實例 (例如平行測試) 才不會互搶
fn headless_profile_dir() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("get_novel-headless-{}-{n}", std::process::id()))
}

/// 注入反偵測腳本，隱藏 navigator.webdriver 等 CDP 特徵，大幅提高人工點擊 Turnstile 的通過率
async fn inject_stealth_script(page: &Page) -> Result<(), NovelError> {
    page.execute(AddScriptToEvaluateOnNewDocumentParams {
        source: r"
            Object.defineProperty(navigator, 'webdriver', { get: () => undefined });
            window.chrome = { runtime: {} };
            Object.defineProperty(navigator, 'languages', { get: () => ['zh-TW', 'zh', 'en-US', 'en'] });
        "
        .to_string(),
        world_name: None,
        include_command_line_api: None,
        run_immediately: None,
    })
    .await
    .map_err(|e| NovelError::BrowserError(e.to_string()))?;
    Ok(())
}

/// 啟動瀏覽器：依 `headless` 決定有頭/無頭，並掛載指定的 `profile_dir`
async fn launch_browser(headless: bool, profile_dir: &Path) -> Result<(Browser, Page), NovelError> {
    let (width, height) = (1280, 800);

    let mut config_builder = BrowserConfig::builder()
        .window_size(width, height)
        .viewport(Viewport {
            width,
            height,
            device_scale_factor: None,
            emulating_mobile: false,
            is_landscape: true,
            has_touch: false,
        })
        .arg("--disable-dev-shm-usage")
        .arg("--disable-blink-features=AutomationControlled")
        .arg("--lang=zh-TW")
        .user_data_dir(profile_dir);

    config_builder = if headless {
        config_builder.new_headless_mode().arg("--disable-gpu")
    } else {
        // 互動模式保留真實 GPU 渲染指紋
        config_builder.with_head()
    };

    let config = config_builder.build().map_err(NovelError::BrowserError)?;

    let (browser, mut handler) = Browser::launch(config)
        .await
        .map_err(|e| NovelError::BrowserError(e.to_string()))?;

    // 啟動背景 Task 維持與 Chrome 的 WebSocket 連線
    tokio::spawn(async move { while handler.next().await.is_some() {} });

    // 取得初始分頁並注入反偵測腳本
    for _ in 0..5 {
        if let Ok(pages) = browser.pages().await
            && let Some(page) = pages.first().cloned()
        {
            inject_stealth_script(&page).await?;
            return Ok((browser, page));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let page = browser
        .new_page("about:blank")
        .await
        .map_err(|e| NovelError::BrowserError(e.to_string()))?;
    inject_stealth_script(&page).await?;
    Ok((browser, page))
}

/// 載入頁面並回傳 HTML
async fn load_page(page: &Page, url: &Url, delay_base_ms: u64) -> Result<String, String> {
    // 15 秒跳轉逾時保護，避免網路卡死導致整個程式無限掛起
    tokio::time::timeout(Duration::from_secs(15), page.goto(url.as_str()))
        .await
        .map_err(|_| "網頁載入超時".to_string())?
        .map_err(|e| format!("網頁載入失敗: {e}"))?;

    // 結合奈秒時間產生隨機延遲 (500ms ~ 1500ms)
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(500, |d| u64::from(d.subsec_nanos()));
    let jitter = (nanos % 1000) + 500;
    tokio::time::sleep(Duration::from_millis(delay_base_ms + jitter)).await;

    page.content()
        .await
        .map_err(|e| format!("讀取網頁失敗: {e}"))
}

/// 解析單一頁面，回傳該頁內容與下一頁網址
fn parse_page(
    noveler: &dyn Noveler,
    html: String,
    order: &str,
) -> Result<(Chapter, Option<Url>), NovelError> {
    let document = visdom::Vis::load(html)?;
    let chapter = noveler.get_chapter(&document, order)?;
    let next_page = noveler.get_next_page(&document)?;
    Ok((chapter, next_page))
}

/// 下載一個章節 (含所有分頁)。回傳 None 表示放棄此章節
async fn fetch_chapter(
    noveler: &dyn Noveler,
    page: &Page,
    order: &str,
    mut url: Url,
    options: DownloadOptions,
    pb: &ProgressBar,
) -> Option<Chapter> {
    let mut title = String::new();
    let mut texts = Vec::new();
    let mut attempts = 0;
    // 標記是否剛完成人工驗證（若為 true，直接讀取當前已跳轉的頁面內容，避免重複 goto 再次觸發驗證）
    let mut read_current_page = false;

    loop {
        attempts += 1;
        pb.set_message(format!("下載中 [{order}]"));

        let html_result = if read_current_page {
            read_current_page = false;
            page.content()
                .await
                .map_err(|e| format!("讀取已驗證網頁失敗: {e}"))
        } else {
            load_page(page, &url, options.delay_base_ms).await
        };

        match html_result {
            Err(e) => {
                pb.println(format!("⚠️ [{order}] {e} ({attempts}/{MAX_ATTEMPTS})"));
            }
            Ok(html) => match parse_page(noveler, html, order) {
                Ok((chapter, next_page)) => {
                    if title.is_empty() {
                        title = chapter.title;
                    }
                    texts.push(chapter.text);

                    let Some(next_url) = next_page else {
                        return Some(Chapter {
                            order: order.to_string(),
                            title,
                            text: texts.join("\n\n"),
                        });
                    };
                    pb.println(format!("🔗 [{order}] 偵測到章節分頁，繼續載入下一頁..."));
                    url = next_url;
                    attempts = 0;
                    continue;
                }
                Err(e) => {
                    pb.println(format!(
                        "⚠️ [{order}] 解析失敗: {e} ({attempts}/{MAX_ATTEMPTS})"
                    ));
                    if options.interactive {
                        match wait_for_user_cf_verification("無法解析網頁內文", Some(pb)) {
                            UserChoice::Skip => return None,
                            UserChoice::Retry => {
                                // 使用者在視窗手動點擊通過後，網頁通常已自動跳轉為內文頁，下輪直接讀取
                                read_current_page = true;
                                attempts = 0;
                                continue;
                            }
                        }
                    }
                }
            },
        }

        if attempts >= MAX_ATTEMPTS {
            return None;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

pub(crate) async fn download_novel(
    noveler: Arc<dyn Noveler>,
    url_contents: &str,
    dir: &Path,
    options: DownloadOptions,
) -> Result<DownloadReport, NovelError> {
    println!("🚀 正在啟動本機 Chrome 瀏覽器...");
    let headless = !options.interactive;
    let profile_dir = if headless {
        headless_profile_dir()
    } else {
        interactive_profile_dir()
    };

    let (mut browser, page) = launch_browser(headless, &profile_dir).await?;

    println!("🌐 導航至目錄頁：{url_contents}");
    page.goto(url_contents)
        .await
        .map_err(|e| NovelError::BrowserError(e.to_string()))?;

    tokio::time::sleep(Duration::from_millis(1000)).await;

    let (document, book) = loop {
        let html = page
            .content()
            .await
            .map_err(|e| NovelError::BrowserError(e.to_string()))?;
        let doc = visdom::Vis::load(html)?;

        if let Ok(b) = noveler.get_book_info(&doc)
            && !b.author.is_empty()
            && !b.name.is_empty()
        {
            break (doc, b);
        }

        if !options.interactive
            || wait_for_user_cf_verification("無法讀取小說目錄資訊", None) == UserChoice::Skip
        {
            let _ = browser.close().await;
            let _ = browser.wait().await;
            if headless {
                let _ = tokio::fs::remove_dir_all(&profile_dir).await;
            }
            return Err(NovelError::NotFound("小說基本資訊".to_string()));
        }
    };

    let urls = noveler.get_chapter_urls_sorted(&document)?;
    if urls.is_empty() {
        return Err(NovelError::NotFound("章節列表".to_string()));
    }
    let mut urls = noveler.append_urls_with_orders(urls);
    if let Some(limit) = options.limit {
        urls.truncate(limit);
    }

    let dir = dir
        .join("temp")
        .join(noveler.to_string())
        .join(book.dir_name());
    tokio::fs::create_dir_all(dir.as_path()).await?;

    let total_book_chapters = urls.len() as u64;
    let urls = remove_url_with_exist_file(urls, &dir).await?;
    let remaining_chapters = urls.len() as u64;
    let already_downloaded = total_book_chapters.saturating_sub(remaining_chapters);

    println!(
        "🎬 任務：{book} (總計: {total_book_chapters} 章 | 已完成: {already_downloaded} 章 | 剩餘: {remaining_chapters} 章)",
    );

    let pb = ProgressBar::new(total_book_chapters);
    pb.set_style(
        ProgressStyle::with_template(
            "{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({percent}%) | 剩餘預估: {eta} | {msg}",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("#>-"),
    );
    pb.set_position(already_downloaded);

    let mut failed = Vec::new();
    for (order, url) in urls {
        if let Some(chapter) =
            fetch_chapter(noveler.as_ref(), &page, &order, url.clone(), options, &pb).await
        {
            let chapter = noveler.process_chapter(chapter);
            if chapter.text.trim().is_empty() {
                pb.println(format!("❌ [{order}] 清洗後沒有內文：{url}"));
                failed.push((order, url));
            } else {
                save_chapter(chapter, &dir, &pb).await?;
            }
        } else {
            pb.println(format!("❌ [{order}] 放棄下載：{url}"));
            failed.push((order, url));
        }
    }

    pb.finish_with_message("章節下載結束");
    let _ = browser.close().await;
    let _ = browser.wait().await;

    // 僅清理無頭模式的臨時目錄；互動模式保留 Profile 讓 cf_clearance Cookie 持久化
    if headless {
        let _ = tokio::fs::remove_dir_all(&profile_dir).await;
    }

    Ok(DownloadReport { dir, failed })
}

/// 將目錄頁資料夾內的所有獨立 .txt 依序高效合併（使用緩衝區寫入並保持輸出精簡）
pub(crate) async fn combine_txt(dir: &Path) -> Result<(), NovelError> {
    // 不使用 set_extension：書名含 "." 時會被截斷
    let mut save_path = dir.as_os_str().to_owned();
    save_path.push(".txt");
    let save_path = PathBuf::from(save_path);

    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut paths: Vec<PathBuf> = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "txt") && path.is_file() {
            paths.push(path);
        }
    }
    paths.sort_unstable();

    let total_files = paths.len();
    let save_path_clone = save_path.clone();

    tokio::task::spawn_blocking(move || -> Result<(), NovelError> {
        let file = fs::File::create(&save_path_clone)?;
        let mut writer = io::BufWriter::with_capacity(256 * 1024, file);

        for path in &paths {
            let mut input = fs::File::open(path)?;
            io::copy(&mut input, &mut writer)?;
            writer.write_all(b"\n\n")?;
        }
        writer.flush()?;
        Ok(())
    })
    .await
    .map_err(|e| NovelError::StdIOError(io::Error::other(e.to_string())))??;

    println!(
        "📝 已將 {} 個章節合併至：{}",
        total_files,
        save_path.display()
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
    use regex::Regex;
    use reqwest::IntoUrl;
    use std::{
        env,
        sync::atomic::{AtomicI32, Ordering as AtomicOrdering},
    };
    use tempfile::TempDir;

    use super::*;

    fn test_options() -> DownloadOptions {
        DownloadOptions {
            delay_base_ms: 1000,
            limit: None,
            interactive: false,
        }
    }

    /// 線上測試只抓前 3 章
    async fn download_online(noveler: Arc<dyn Noveler>, url: &str, dir: &Path) -> PathBuf {
        let options = DownloadOptions {
            limit: Some(3),
            ..test_options()
        };
        let report = download_novel(noveler, url, dir, options)
            .await
            .expect("download ok");
        assert!(report.failed.is_empty(), "failed = {:?}", report.failed);
        report.dir
    }

    async fn guess_coding<T: IntoUrl>(url: T) -> (&'static encoding_rs::Encoding, bool) {
        let resp = reqwest::get(url).await.unwrap();
        let body_bytes = resp.bytes().await.unwrap();
        let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
        detector.feed(&body_bytes, true);
        (detector.guess(None, Utf8Detection::Allow), true)
    }

    #[ignore = "Used for detecting coding"]
    #[tokio::test]
    async fn test_guess_coding() {
        dbg!(guess_coding("https://www.qbtr.cc/tongren/3655.html").await);
    }

    struct FakeNoveler {
        re: Regex,
        host: String,
        num: AtomicI32,
    }

    impl FakeNoveler {
        fn new(host: String) -> Self {
            Self {
                re: Regex::new(r"text").expect("pattern"),
                host,
                num: AtomicI32::new(1),
            }
        }
    }

    impl Display for FakeNoveler {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "FakeNoveler")
        }
    }

    impl Noveler for FakeNoveler {
        fn get_book_info(&self, _document: &Elements) -> Result<Book, NovelError> {
            Ok(Book {
                name: "name".to_string(),
                author: "author".to_string(),
            })
        }

        fn get_chapter_urls_sorted(&self, _document: &Elements) -> Result<Vec<Url>, NovelError> {
            Ok((1..)
                .take(10)
                .map(|n| Url::parse(&format!("{}/{n}", self.host)).unwrap())
                .collect())
        }

        fn get_chapter(&self, _document: &Elements, order: &str) -> Result<Chapter, NovelError> {
            Ok(Chapter {
                order: order.to_string(),
                title: format!("title_{order}"),
                text: format!("text_{order}"),
            })
        }

        fn get_next_page(&self, _document: &Elements) -> Result<Option<Url>, NovelError> {
            let num = self.num.fetch_add(1, AtomicOrdering::Relaxed);
            if num > 10 {
                Ok(None)
            } else {
                Ok(Some(Url::parse(&format!("{}/next_page/{num}", self.host))?))
            }
        }

        fn process_chapter(&self, chapter: Chapter) -> Chapter {
            Chapter {
                text: self
                    .re
                    .replace_all(&chapter.text, "text_process")
                    .to_string(),
                ..chapter
            }
        }
    }

    #[tokio::test]
    async fn test_save_chapter() {
        let dir = TempDir::with_prefix("noveler_test_save_chapter").unwrap();

        let chapter = Chapter {
            order: "order".to_string(),
            title: "title".to_string(),
            text: "text".to_string(),
        };
        save_chapter(chapter.clone(), dir.path(), &ProgressBar::hidden())
            .await
            .unwrap();

        let file_path = dir.path().join(file_name(&chapter.order));
        assert!(file_path.is_file());
        assert_eq!(
            tokio::fs::read_to_string(&file_path).await.unwrap(),
            "title\n\ntext"
        );
    }

    #[tokio::test]
    async fn test_basic_noveler() {
        let mut server = mockito::Server::new_async().await;
        let url = server.url();
        let dir = TempDir::with_prefix("noveler_test_basic_noveler").unwrap();

        // 幫 Mock 伺服器註冊根目錄網址（/），並給予一個合法的 HTML 內文
        // 這樣 Chrome 導航進去時才不會彈出 ERR_HTTP_RESPONSE_CODE_FAILURE 錯誤
        let _contents_mock = server
            .mock("GET", "/")
            .with_status(200)
            .with_header("content-type", "text/html; charset=utf-8")
            .with_body(
                "<html><head><title>測試小說目錄</title></head><body><h1>目錄頁</h1></body></html>",
            )
            .create_async()
            .await;

        // 因為 FakeNoveler 內部會去抓 1..10 的章節網址，
        // 我們需要幫這 10 個章節的網址（如 /1, /2...）也註冊好合法的網頁回應，讓 Chrome 線性下載不卡住
        let mut chapter_mocks = Vec::new();
        for n in 1..=10 {
            let path_string = format!("/{n}");
            let next_page_string = format!("/next_page/{n}");

            // 1. 主章節頁
            let mock1 = server
                .mock("GET", path_string.as_str())
                .with_status(200)
                .with_header("content-type", "text/html; charset=utf-8")
                .with_body(format!("<html><body><div class=\"name\">標題_{n}</div><div class=\"content\">內文_{n}</div></body></html>"))
                .create_async()
                .await;

            // 2. 補上對應的章節內下一頁 Mock，讓 Chrome 有東西可以載入
            let mock2 = server
                .mock("GET", next_page_string.as_str())
                .with_status(200)
                .with_header("content-type", "text/html; charset=utf-8")
                .with_body(format!("<html><body><div class=\"name\">標題_{n}_n</div><div class=\"content\">內文_{n}_n</div></body></html>"))
                .create_async()
                .await;

            chapter_mocks.push(mock1);
            chapter_mocks.push(mock2);
        }

        let chapter_dir = download_novel(
            Arc::new(FakeNoveler::new(url.clone())) as Arc<dyn Noveler>,
            url.as_str(),
            dir.path(),
            test_options(),
        )
        .await
        .unwrap();
        assert_eq!(chapter_dir.failed, []);
        let chapter_dir = chapter_dir.dir;

        for n in 1..=10u32 {
            assert!(
                dir.path()
                    .join(format!("temp/FakeNoveler/author_name/{n:05}.txt"))
                    .exists()
            );
        }
        assert_eq!(
            tokio::fs::read_to_string(dir.path().join("temp/FakeNoveler/author_name/00001.txt"))
                .await
                .unwrap(),
            "title_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001"
        );

        combine_txt(&chapter_dir).await.unwrap();
        assert_eq!(
            tokio::fs::read_to_string(dir.path().join("temp/FakeNoveler/author_name.txt"))
                .await
                .unwrap(),
            "title_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntext_process_00001\n\ntitle_00002\n\ntext_process_00002\n\ntitle_00003\n\ntext_process_00003\n\ntitle_00004\n\ntext_process_00004\n\ntitle_00005\n\ntext_process_00005\n\ntitle_00006\n\ntext_process_00006\n\ntitle_00007\n\ntext_process_00007\n\ntitle_00008\n\ntext_process_00008\n\ntitle_00009\n\ntext_process_00009\n\ntitle_00010\n\ntext_process_00010\n\n"
        );

        dir.close().unwrap();
    }

    #[test]
    fn test_find_platform() {
        for url in [
            "https://tw.hjwzw.com/Book/Chapter/48386",
            "https://www.piaotia.com/html/14/14881/",
            "https://uukanshu.cc/book/20692/",
            "https://czbooks.net/n/uhemc",
            "https://www.novel543.com/0413188175/dir",
            "https://www.qbtr.cc/tongren/3655.html",
        ] {
            assert!(find_platform(url).is_some(), "{url}");
        }
        assert!(find_platform("https://czbooks.net.evil.com/n/1").is_none());
        assert!(find_platform("https://evilqbtr.cc/").is_none());
        assert!(find_platform("not a url").is_none());
    }

    #[test]
    fn test_dir_name() {
        let book = Book {
            name: "a/b: c? 2.0...".to_string(),
            author: "x".to_string(),
        };
        assert_eq!(book.dir_name(), "x_a_b_ c_ 2.0");
    }

    #[test]
    fn test_parse_choice() {
        assert_eq!(parse_choice(0, ""), UserChoice::Skip);
        assert_eq!(parse_choice(2, "s\n"), UserChoice::Skip);
        assert_eq!(parse_choice(1, "\n"), UserChoice::Retry);
    }

    #[tokio::test]
    async fn test_combine_txt_keeps_dotted_name() {
        let tmp = TempDir::with_prefix("noveler_test_combine").unwrap();
        let dir = tmp.path().join("a_book 2.0");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("00001.txt"), "one").unwrap();
        std::fs::write(dir.join("00002.part"), "half").unwrap();
        combine_txt(&dir).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("a_book 2.0.txt")).unwrap(),
            "one\n\n"
        );
    }

    /// 抓不到章節的頁面要記錄為失敗，且不得留下檔案
    #[tokio::test]
    async fn test_failed_chapter_is_reported() {
        let mut server = mockito::Server::new_async().await;
        let url = server.url();
        let dir = TempDir::with_prefix("noveler_test_failed").unwrap();
        let _mock = server
            .mock("GET", mockito::Matcher::Any)
            .with_header("content-type", "text/html; charset=utf-8")
            .with_body("<html><body>blocked</body></html>")
            .create_async()
            .await;

        let noveler = Arc::new(BrokenNoveler(url.clone()));
        let options = DownloadOptions {
            delay_base_ms: 0,
            limit: Some(1),
            interactive: false,
        };
        let report = download_novel(noveler, &url, dir.path(), options)
            .await
            .unwrap();
        assert_eq!(report.failed.len(), 1);
        assert_eq!(std::fs::read_dir(report.dir).unwrap().count(), 0);
    }

    struct BrokenNoveler(String);

    impl Display for BrokenNoveler {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "BrokenNoveler")
        }
    }

    impl Noveler for BrokenNoveler {
        fn get_book_info(&self, _document: &Elements) -> Result<Book, NovelError> {
            Ok(Book {
                name: "name".to_string(),
                author: "author".to_string(),
            })
        }
        fn get_chapter_urls_sorted(&self, _document: &Elements) -> Result<Vec<Url>, NovelError> {
            Ok(vec![Url::parse(&format!("{}/1", self.0))?])
        }
        fn get_chapter(&self, _document: &Elements, _order: &str) -> Result<Chapter, NovelError> {
            Err(NovelError::NotFound("Chapter Title".to_string()))
        }
        fn get_next_page(&self, _document: &Elements) -> Result<Option<Url>, NovelError> {
            Ok(None)
        }
        fn process_chapter(&self, chapter: Chapter) -> Chapter {
            chapter
        }
    }

    #[ignore = "Online Test sometimes with env cf_clearance for Cloudflare"]
    #[tokio::test]
    async fn test_czbooks() {
        let dir = TempDir::with_prefix("noveler_test_czbooks").unwrap();
        let url = "https://czbooks.net/n/uhemc";
        let noveler = Czbooks::new().expect("create Czbooks ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Online Test"]
    #[tokio::test]
    async fn test_hjwzw() {
        let dir = TempDir::with_prefix("noveler_test_hjwzw").unwrap();
        let url = "https://tw.hjwzw.com/Book/Chapter/48386";
        let noveler = Hjwzw::new(url).expect("create Hjwzw ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Online Test"]
    #[tokio::test]
    async fn test_novel543() {
        let dir = TempDir::with_prefix("noveler_test_novel543").unwrap();
        let url = "https://www.novel543.com/0413188175/dir";
        let noveler = Novel543::new(url).expect("create Novel543 ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Online Test"]
    #[tokio::test]
    async fn test_piaotia() {
        let dir = TempDir::with_prefix("noveler_test_piaotia").unwrap();
        let url = "https://www.piaotia.com/html/14/14881/";
        let noveler = Piaotia::new(url).expect("create Piaotia ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Online Test"]
    #[tokio::test]
    async fn test_qbtr() {
        let dir = TempDir::with_prefix("noveler_test_qbtr").unwrap();
        let url = "https://www.qbtr.cc/tongren/3655.html";
        let noveler = Qbtr::new(url).expect("create Qbtr ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Online Test"]
    #[tokio::test]
    async fn test_uukanshu() {
        let dir = TempDir::with_prefix("noveler_test_uukanshu").unwrap();
        let url = "https://uukanshu.cc/book/20692/";
        let noveler = UUkanshu::new(url).expect("create UUkanshu ok");
        let chapter_dir = download_online(Arc::new(noveler), url, dir.path()).await;
        combine_txt(&chapter_dir).await.expect("combine txt ok");
        dir.close().unwrap();
    }

    #[ignore = "Used for HTML parser benchmark comparison"]
    #[test]
    fn test_compare_parser() {
        let html = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/czbooks/contents.html"
        ));
        let selector = r"ul.nav.chapter-list > li > a";
        let n = 100;

        {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let document = nipper::Document::from(html);
                let a = document
                    .select(selector)
                    .iter()
                    .next()
                    .unwrap()
                    .attr("href")
                    .unwrap()
                    .to_string();
                assert_eq!(a, "//czbooks.net/n/uilla7/und20");
            }
            println!("nipper {:?}", start.elapsed());
        }
        {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let document = scraper::Html::parse_document(html);
                let sel = scraper::Selector::parse(selector).unwrap();
                let a = document
                    .select(&sel)
                    .next()
                    .unwrap()
                    .value()
                    .attr("href")
                    .unwrap();
                assert_eq!(a, "//czbooks.net/n/uilla7/und20");
            }
            println!("scraper {:?}", start.elapsed());
        }
        {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let document = visdom::Vis::load(html).unwrap();
                let a = document
                    .find(selector)
                    .first()
                    .attr("href")
                    .unwrap()
                    .to_string();
                assert_eq!(a, "//czbooks.net/n/uilla7/und20");
            }
            println!("visdom {:?}", start.elapsed());
        }
        {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let document = accessibility_scraper::Html::parse_document(html);
                let sel = accessibility_scraper::Selector::parse(selector).unwrap();
                let a = document
                    .select(&sel)
                    .next()
                    .unwrap()
                    .value()
                    .attr("href")
                    .unwrap();
                assert_eq!(a, "//czbooks.net/n/uilla7/und20");
            }
            println!("accessibility-scraper {:?}", start.elapsed());
        }
        {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let document = crabquery::Document::from(html);
                let a = document
                    .select(selector)
                    .first()
                    .unwrap()
                    .attr("href")
                    .unwrap();
                assert_eq!(a, "//czbooks.net/n/uilla7/und20");
            }
            println!("crabquery {:?}", start.elapsed());
        }
    }
}
