/// 飄天 <https://www.piaotia.com/>
use super::{Book, Chapter, NovelError, Noveler};
use regex::Regex;
use std::fmt::{self, Display};
use url::Url;
use visdom::types::Elements;

pub(crate) struct Piaotia {
    base: Url,
    line_break: Regex,
}

impl Piaotia {
    pub(crate) fn new(url: &str) -> Result<Self, NovelError> {
        Ok(Self {
            base: Url::parse(url)?,
            line_break: Regex::new(r"(?i)<br\s*/?>")?,
        })
    }
}

impl Display for Piaotia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "飄天")
    }
}

impl Noveler for Piaotia {
    fn get_book_info(&self, document: &Elements) -> Result<Book, NovelError> {
        let name = document
            .find(r"div.title h1")
            .text()
            .replace("最新章节", "");
        let author = document
            .find(r"meta[name=author]")
            .attr("content")
            .ok_or(NovelError::NotFound("author content".to_string()))?
            .to_string();
        Ok(Book { name, author })
    }

    fn get_chapter_urls_sorted(&self, document: &Elements) -> Result<Vec<Url>, NovelError> {
        document
            .find(r"div.centent li a")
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
        let title = document.find(r"H1").text().trim().to_string();
        if title.is_empty() {
            return Err(NovelError::NotFound("Chapter Title".to_string()));
        }

        // 正文是 div#content 的直接文字 (此區塊由 GetFont() 寫入)，其餘子元素是導覽列與廣告
        let content = document.find(r"div#content").cloned();
        content
            .find("h1, div, table, center, ins, script, style, iframe")
            .remove();
        let html = self
            .line_break
            .replace_all(&content.html(), "\n")
            .into_owned();
        let text = visdom::Vis::load(format!(r#"<div id="text">{html}</div>"#))?
            .find("div#text")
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

    fn get_next_page(&self, _document: &Elements) -> Result<Option<Url>, NovelError> {
        Ok(None)
    }

    fn process_chapter(&self, chapter: Chapter) -> Chapter {
        let text = chapter
            .text
            .replace("本站网站", "")
            .split('\n')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<&str>>()
            .join("\n");
        Chapter { text, ..chapter }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CONTENTS: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/piaotia/contents.html"
    ));
    static CHAPTER: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/piaotia/chapter.html"
    ));
    static CHAPTER2: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/piaotia/chapter2.html"
    ));

    static CHAPTER_LIVE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/piaotia/chapter_live.html"
    ));

    /// 靜態原始碼沒有 div#content，模擬瀏覽器執行 `GetFont()` 寫入的結果
    fn run_get_font(html: &str) -> String {
        let script = r#"<script language="javascript">GetFont();</script>"#;
        assert!(html.contains(script));
        html.replace(script, &format!(r#"{script}<div id="content">"#))
    }

    // 專為離線測試寫的 GBK 轉 UTF-8 輔助函式
    fn decode_gbk(bytes: &[u8]) -> String {
        let (decoded, _, _) = encoding_rs::GBK.decode(bytes);
        decoded.into_owned()
    }

    #[test]
    fn test_get_book_info() {
        let novel = Piaotia::new("https://www.piaotia.com/html/14/14881/").unwrap();
        let html = decode_gbk(CONTENTS);
        let document = visdom::Vis::load(html).unwrap();
        let book = novel.get_book_info(&document).unwrap();
        assert_eq!(
            book,
            Book {
                name: "射手凶猛".to_string(),
                author: "初四兮".to_string()
            }
        );
    }

    #[test]
    fn test_get_chapter_urls_sorted() {
        let novel = Piaotia::new("https://www.piaotia.com/html/14/14881/").unwrap();
        let html = String::from_utf8_lossy(CONTENTS).into_owned();
        let document = visdom::Vis::load(html).unwrap();
        let urls = novel.get_chapter_urls_sorted(&document).unwrap();
        assert_eq!(
            urls.first().unwrap(),
            &Url::parse("https://www.piaotia.com/html/14/14881/9983851.html").unwrap()
        );
        assert_eq!(
            urls.last().unwrap(),
            &Url::parse("https://www.piaotia.com/html/14/14881/10573157.html").unwrap()
        );
    }

    #[test]
    fn test_get_chapter_content() {
        let novel = Piaotia::new("https://www.piaotia.com/html/14/14881/").unwrap();
        let html = run_get_font(&decode_gbk(CHAPTER));
        let document = visdom::Vis::load(html).unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        assert_eq!(chapter.order, "1");
        assert_eq!(chapter.title, "射手凶猛 第一章 老地方");
        let chapter = novel.process_chapter(chapter);
        assert!(chapter.text.starts_with("六月的首都日渐炎热。"));
        assert!(chapter.text.ends_with("“开个机子。”"));
    }

    #[test]
    fn test_get_chapter_content_2() {
        let novel = Piaotia::new("https://www.piaotia.com/html/15/15299/").unwrap();
        let html = run_get_font(&decode_gbk(CHAPTER2));
        let document = visdom::Vis::load(html).unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        assert_eq!(chapter.order, "1");
        assert_eq!(chapter.title, "我本无意成仙  第1章 一笑出门去，千里落花风");
        let chapter = novel.process_chapter(chapter);
        assert!(chapter.text.starts_with("碧蓝的天空上飘着几朵积云"));
        assert!(chapter.text.ends_with("宋游依旧坐着，看那群人走近。"));
    }

    /// 實際瀏覽器畫面：廣告區塊內含 script 與 style
    #[test]
    fn test_live_page_without_ads() {
        let novel = Piaotia::new("https://www.piaotia.com/html/14/14881/").unwrap();
        let document = visdom::Vis::load(CHAPTER_LIVE).unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        let text = novel.process_chapter(chapter).text;

        assert!(text.starts_with("六月的首都日渐炎热。\n"));
        assert!(text.ends_with("“开个机子。”"));
        for junk in ["function", "var ", "{", "}", "快捷键", "返回"] {
            assert!(!text.contains(junk), "殘留 {junk}");
        }
    }

    #[test]
    fn test_get_next_page() {
        let novel = Piaotia::new("https://www.piaotia.com/html/14/14881/").unwrap();
        let html = String::from_utf8_lossy(CHAPTER).into_owned();
        let document = visdom::Vis::load(html).unwrap();
        assert_eq!(novel.get_next_page(&document).unwrap(), None);
    }
}
