/// 稷下書院 <https://www.novel543.com/>
use super::{Book, Chapter, NovelError, Noveler};
use regex::Regex;
use std::fmt::{self, Display};
use url::Url;
use visdom::types::Elements;

/// 網站以罕用字取代常用字 (由自訂字型顯示成原字)，在此還原
const SUBSTITUTIONS: [(char, char); 19] = [
    ('\u{3955}', '刀'),
    ('\u{39B3}', '之'),
    ('\u{3C55}', '的'),
    ('\u{3CD4}', '到'),
    ('\u{3D59}', '句'),
    ('\u{3E4F}', '主'),
    ('\u{4031}', '百'),
    ('\u{4032}', '同'),
    ('\u{40E2}', '行'),
    ('\u{42E4}', '回'),
    ('\u{4320}', '加'),
    ('\u{4613}', '因'),
    ('\u{46CD}', '事'),
    ('\u{49A3}', '向'),
    ('\u{4B79}', '公'),
    ('\u{4B7E}', '者'),
    ('\u{4D91}', '扯'),
    ('\u{5677}', '交'),
    ('\u{6B1C}', '器'),
];

fn restore(text: &str) -> String {
    text.chars()
        .map(|c| {
            SUBSTITUTIONS
                .iter()
                .find(|(from, _)| *from == c)
                .map_or(c, |(_, to)| *to)
        })
        .collect()
}

/// 分頁尾端的廣告區塊，只移除整行符合者
fn is_ad_line(line: &str) -> bool {
    matches!(
        line,
        "Ads by PubFuture" | "應廣大讀者的要求, 現推出VIP會員免廣告功能" | "點擊查看"
    ) || line.starts_with("VIP免廣告閱讀在 ttread.net")
}

/// 取得章節檔名中的編號，例如 `8001_1_2.html` -> `["8001", "1", "2"]`
fn page_ids(url: &Url) -> Option<Vec<&str>> {
    let file = url.path_segments()?.next_back()?;
    Some(file.strip_suffix(".html")?.split('_').collect())
}

pub(crate) struct Novel543 {
    base: Url,
    line_break: Regex,
    page_suffix: Regex,
    site_tip: Regex,
}

impl Novel543 {
    pub(crate) fn new(url: &str) -> Result<Self, NovelError> {
        let mut base = Url::parse(url)?;

        match base.path_segments_mut() {
            Ok(mut path) => {
                path.clear();
            }
            Err(()) => return Err(NovelError::CannotBeABase(url.to_string())),
        }

        base.set_query(None);
        Ok(Self {
            base,
            line_break: Regex::new(r"(?i)<br\s*/?>|</p>")?,
            page_suffix: Regex::new(r"\s*\(\d+/\d+\)$")?,
            // 網站插在內文中的公告，延續到該行結尾
            site_tip: Regex::new(r"溫馨提示:[^\n]*")?,
        })
    }
}

impl Display for Novel543 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "稷下書院")
    }
}

impl Noveler for Novel543 {
    fn get_book_info(&self, document: &Elements) -> Result<Book, NovelError> {
        let name = document
            .find(r"h1.title.is-2")
            .text()
            .replace(" 章節列表", "");
        let author = document
            .find(r"h2.title.is-4")
            .text()
            .replace("作者 / ", "");
        Ok(Book { name, author })
    }

    fn get_chapter_urls_sorted(&self, document: &Elements) -> Result<Vec<Url>, NovelError> {
        document
            .find(r"ul.flex.one.two-700.three-900.all > li > a")
            .into_iter()
            .map(|x| {
                x.get_attribute("href")
                    .map(|attr| attr.to_string())
                    .ok_or(NovelError::NotFound("href".to_string()))
            })
            .map(|x| x.and_then(|url_str| self.base.join(&url_str).map_err(NovelError::ParseError)))
            .collect()
    }

    fn get_chapter(&self, document: &Elements, order: &str) -> Result<Chapter, NovelError> {
        let title = document
            .find(r"#chapterWarp > div.chapter-content.px-3 > h1")
            .text()
            .trim()
            .to_string();
        if title.is_empty() {
            return Err(NovelError::NotFound("Chapter Title".to_string()));
        }

        // 段落以 <br> 分隔，直接取 text() 會遺失換行
        let content = document
            .find(r"#chapterWarp > div.chapter-content.px-3 > div")
            .cloned();
        content
            .find("script, style, ins, iframe, noscript, .gadBlock")
            .remove();
        let html = self
            .line_break
            .replace_all(&content.html(), "\n")
            .into_owned();
        let text = visdom::Vis::load(format!(r#"<div id="content">{html}</div>"#))?
            .find("div#content")
            .text();
        if text.trim().is_empty() {
            return Err(NovelError::NotFound("Chapter Text".to_string()));
        }

        Ok(Chapter {
            order: order.to_string(),
            title,
            text,
        })
    }

    fn get_next_page(&self, document: &Elements) -> Result<Option<Url>, NovelError> {
        let curr_page = document
            .find(r"head > link[rel=canonical]")
            .attr("href")
            .ok_or(NovelError::NotFound("curr_page href".to_string()))?
            .to_string();
        let curr_page = Url::parse(&curr_page)?;

        let next_page = document
            .find(r"#read > div > div.warp.my-5.foot-nav > a:nth-child(5)")
            .attr("href")
            .ok_or(NovelError::NotFound("next_page href".to_string()))?
            .to_string();
        let next_page = self.base.join(&next_page)?;

        // 同一章節的分頁: {書}_{章}_{頁}.html，前兩段編號相同
        let same_chapter = match (page_ids(&curr_page), page_ids(&next_page)) {
            (Some(curr), Some(next)) => {
                next.len() == 3 && curr.len() >= 2 && curr[..2] == next[..2]
            }
            _ => false,
        };

        Ok(same_chapter.then_some(next_page))
    }

    fn process_chapter(&self, chapter: Chapter) -> Chapter {
        let title = restore(&self.page_suffix.replace(&chapter.title, ""));
        let text = restore(&chapter.text);
        let text = self.site_tip.replace_all(&text, "");
        let text = text
            .split('\n')
            .map(str::trim)
            .filter(|s| !s.is_empty() && !is_ad_line(s))
            .collect::<Vec<_>>()
            .join("\n");

        // 對照表以外的罕用字多半是尚未收錄的替換字，提醒使用者補充
        let mut unknown: Vec<char> = title
            .chars()
            .chain(text.chars())
            .filter(|c| ('\u{3400}'..='\u{4DBF}').contains(c))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        if !unknown.is_empty() {
            let list: Vec<String> = unknown
                .iter()
                .map(|c| format!("{c}(U+{:04X})", u32::from(*c)))
                .collect();
            eprintln!(
                "⚠️ [{}] 有尚未收錄的替換字: {}",
                chapter.order,
                list.join(" ")
            );
        }

        Chapter {
            title,
            text,
            ..chapter
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::noveler::{DownloadOptions, download_novel};

    use super::*;

    static CONTENTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/novel543/contents.html"
    ));
    static CHAPTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/novel543/chapter.html"
    ));

    #[test]
    fn test_get_book_info() {
        let document = visdom::Vis::load(CONTENTS).unwrap();
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        let book = novel.get_book_info(&document).unwrap();
        assert_eq!(
            book,
            Book {
                name: "我的大寶劍".to_string(),
                author: "學霸殿下".to_string()
            }
        );
    }

    #[test]
    fn test_get_chapter_urls_sorted() {
        let document = visdom::Vis::load(CONTENTS).unwrap();
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        let urls = novel.get_chapter_urls_sorted(&document).unwrap();
        assert_eq!(
            urls.first().unwrap(),
            &Url::parse("https://www.novel543.com/0413188175/8001_1.html").unwrap()
        );
        assert_eq!(
            urls.last().unwrap(),
            &Url::parse("https://www.novel543.com/0413188175/8001_1250.html").unwrap()
        );
    }

    #[test]
    fn test_get_chapter_content() {
        let document = visdom::Vis::load(CHAPTER).unwrap();
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        assert_eq!(chapter.order, "1");
        assert_eq!(
            chapter.title,
            "我的大寶劍 - 第一章 這不是性騷擾,所以不許投訴我! (1/2)"
        );
        let chapter = novel.process_chapter(chapter);
        assert!(chapter.text.starts_with("時為始皇曆1840年"));
        assert!(chapter.text.ends_with("可是相當相當寶貴的人生經驗啊。"));
        assert_eq!(
            chapter.title,
            "我的大寶劍 - 第一章 這不是性騷擾,所以不許投訴我!"
        );
        assert!(chapter.text.contains("久違的和平回歸"));
        assert!(
            !chapter
                .text
                .chars()
                .any(|c| ('\u{3400}'..='\u{4DBF}').contains(&c))
        );
        // 樣本中以 `&#x…;` 寫出的都是替換字，清洗後不得殘留
        let entity = regex::Regex::new(r"&#x([0-9a-fA-F]+);").unwrap();
        for c in entity.captures_iter(CHAPTER) {
            let c = char::from_u32(u32::from_str_radix(&c[1], 16).unwrap()).unwrap();
            assert!(!chapter.text.contains(c), "{c} 未還原");
        }
        // 依網頁的 <br> 分段，引號不得被拆開
        assert_eq!(
            chapter.text.lines().nth(1),
            Some(
                "在漢帝國北部明州城，夜色深沉，萬籟俱寂，一天的喧囂與忙碌之後，這座籠罩在無邊夜幕之下的城市平靜了下來，辛勤工作一天的人們多半已經進入了夢鄉，然而依然有一些特殊的工種，為了填飽肚子、維持生計、實現理想等很多很多理由，依然在辛勤工作著。"
            )
        );
        assert!(!chapter.text.lines().any(|l| l.starts_with('”')));
    }

    #[test]
    fn test_get_next_page() {
        let document = visdom::Vis::load(CHAPTER).unwrap();
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        let url = novel.get_next_page(&document).unwrap().unwrap();
        assert_eq!(
            url,
            Url::parse("https://www.novel543.com/0413188175/8001_1_2.html").unwrap()
        );
    }

    /// 線上版本的廣告腳本直接混在內文中，不在 `.gadBlock` 內
    #[test]
    fn test_remove_inline_ads() {
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        let ads = concat!(
            r#"<script>(function(){ var a = "<div>x</div><br>"; })();</script>"#,
            r#"<div><script>window.onVM5AdLiteReady = function() {};</script></div>"#,
            "溫馨提示: 建議大家登錄使用<br>",
            "<div>Ads by PubFuture<br>應廣大讀者的要求, 現推出VIP會員免廣告功能<br>",
            "VIP免廣告閱讀在 ttread.net (稷下書院VIP站)生效, 開通後請於該網域閱讀<br>",
            "點擊查看</div><br>",
            r#"<style>.ad { color: #000000; }</style>"#,
        );
        let html = CHAPTER.replace("比如說賊。", &format!("{ads}比如說賊。"));
        let document = visdom::Vis::load(html).unwrap();
        let chapter = novel.process_chapter(novel.get_chapter(&document, "1").unwrap());

        for junk in [
            "function",
            "VM5AdLite",
            "color",
            "溫馨提示",
            "x\n",
            "PubFuture",
            "ttread",
            "VIP",
            "點擊查看",
        ] {
            assert!(!chapter.text.contains(junk), "殘留 {junk}");
        }
        assert!(chapter.text.lines().any(|l| l == "比如說賊。"));
    }

    #[test]
    fn test_third_page() {
        let novel = Novel543::new("https://www.novel543.com/0413188175/dir").unwrap();
        // 第 2 頁的 canonical 不論帶不帶頁碼，都要能接到第 3 頁
        for canonical in ["8001_1.html", "8001_1_2.html"] {
            let html = CHAPTER
                .replace(
                    "/0413188175/8001_1.html\" rel=\"canonical\"",
                    &format!("/0413188175/{canonical}\" rel=\"canonical\""),
                )
                .replace("8001_1_2.html\" >", "8001_1_3.html\" >");
            let document = visdom::Vis::load(html).unwrap();
            let next = novel.get_next_page(&document).unwrap().unwrap();
            assert!(next.path().ends_with("8001_1_3.html"));
        }
        // 下一章不算分頁
        let html = CHAPTER.replace("8001_1_2.html\" >", "8001_2.html\" >");
        let document = visdom::Vis::load(html).unwrap();
        assert_eq!(novel.get_next_page(&document).unwrap(), None);
    }

    /// 以真實網頁樣本跑完整的下載流程 (含分頁)
    #[tokio::test]
    async fn test_download_from_local_server() {
        let mut server = mockito::Server::new_async().await;
        let host = server.url();
        let local = |html: &str| html.replace("https://www.novel543.com", &host);
        let page1 = local(CHAPTER);
        let page2 = page1
            .replace("8001_1.html\" rel", "8001_1_2.html\" rel")
            .replace("8001_1_2.html\" >", "8001_2.html\" >");

        let mut mocks = Vec::new();
        for (path, body) in [
            ("/0413188175/dir", local(CONTENTS)),
            ("/0413188175/8001_1.html", page1),
            ("/0413188175/8001_1_2.html", page2),
        ] {
            let mock = server
                .mock("GET", path)
                .with_header("content-type", "text/html; charset=utf-8")
                .with_body(body)
                .create_async()
                .await;
            mocks.push(mock);
        }

        let url = format!("{host}/0413188175/dir");
        let out = tempfile::TempDir::with_prefix("novel543_download").unwrap();
        let options = DownloadOptions {
            delay_base_ms: 0,
            limit: Some(1),
            interactive: false,
        };
        let novel = Arc::new(Novel543::new(&url).unwrap());
        let report = download_novel(novel, &url, out.path(), options)
            .await
            .unwrap();
        assert_eq!(report.failed, []);

        let text = std::fs::read_to_string(report.dir.join("00001.txt")).unwrap();
        assert!(
            text.starts_with(
                "我的大寶劍 - 第一章 這不是性騷擾,所以不許投訴我!\n\n時為始皇曆1840年"
            )
        );
        assert_eq!(text.matches("時為始皇曆1840年").count(), 2);
        assert!(!text.contains("adsbygoogle") && !text.contains('<'));
        if let Ok(path) = std::env::var("DUMP_SAMPLE") {
            std::fs::write(path, text).unwrap();
        }
    }
}
