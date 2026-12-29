/// 黃金屋 <https://tw.hjwzw.com/>
use super::{Book, Chapter, NovelError, Noveler};
use regex::Regex;
use std::fmt::{self, Display};
use url::Url;
use visdom::types::Elements;

pub(crate) struct Hjwzw {
    base: Url,
    text_link_ad: Regex,
}

impl Hjwzw {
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
            // Google 廣告會把正文中的詞包成連結，只保留原詞
            text_link_ad: Regex::new(
                r#"(?s)<a\b[^>]*\bclass="google-anno"[^>]*>.*?<span\b[^>]*\bclass="google-anno-t"[^>]*>(.*?)</span>\s*</a>"#,
            )?,
        })
    }
}

impl Display for Hjwzw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "黃金屋")
    }
}

impl Noveler for Hjwzw {
    fn get_book_info(&self, document: &Elements) -> Result<Book, NovelError> {
        let name = document.find(r"h1").text();
        let author = document
            .find(r"body > div:first-child > table:nth-of-type(7) tr:nth-child(2) a:first-child")
            .text()
            .replace("作者 / ", "");
        Ok(Book { name, author })
    }

    fn get_chapter_urls_sorted(&self, document: &Elements) -> Result<Vec<Url>, NovelError> {
        document
            .find(r"div#tbchapterlist a")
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
            .find(r"table:nth-of-type(7) h1")
            .text()
            .trim()
            .to_string();
        if title.is_empty() {
            return Err(NovelError::NotFound("Chapter Title".to_string()));
        }

        // 廣告會插入額外的 div，不能用順序定位正文
        let content = document
            .cloned()
            .find(r#"div[style*="line-height: 30px"]"#)
            .first();
        content
            .find("script, style, ins, iframe, .google-auto-placed, .google-anno-skip")
            .remove();
        let html = self
            .text_link_ad
            .replace_all(&content.html(), "$1")
            .into_owned();
        let text = visdom::Vis::load(format!(r#"<div id="content">{html}</div>"#))?
            .find("div#content")
            .text();
        if text.is_empty() {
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
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .skip(2)
            .collect::<Vec<&str>>()
            .join("\n");
        Chapter { text, ..chapter }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CONTENTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hjwzw/contents.html"
    ));
    static CHAPTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hjwzw/chapter.html"
    ));
    static CHAPTER_ADS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hjwzw/chapter_ads.html"
    ));
    static CHAPTER_ADS2: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hjwzw/chapter_ads2.html"
    ));
    static CHAPTER2: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/hjwzw/chapter2.html"
    ));

    #[test]
    fn test_get_book_info() {
        let document = visdom::Vis::load(CONTENTS).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/35728").unwrap();
        let book = novel.get_book_info(&document).unwrap();
        assert_eq!(
            book,
            Book {
                name: "修真聊天群".to_string(),
                author: "圣騎士的傳說".to_string()
            }
        );
    }

    #[test]
    fn test_get_chapter_urls_sorted() {
        let document = visdom::Vis::load(CONTENTS).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/35728").unwrap();
        let urls = novel.get_chapter_urls_sorted(&document).unwrap();
        assert_eq!(
            urls.first().unwrap(),
            &Url::parse("https://tw.hjwzw.com/Book/Read/35728,20025406").unwrap()
        );
        assert_eq!(
            urls.last().unwrap(),
            &Url::parse("https://tw.hjwzw.com/Book/Read/35728,18955259").unwrap()
        );
    }

    #[test]
    fn test_get_chapter_content() {
        let document = visdom::Vis::load(CHAPTER).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/35728").unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        assert_eq!(chapter.order, "1");
        assert_eq!(chapter.title, "第一章 黃山真君和九洲一號群");
        let chapter = novel.process_chapter(chapter);
        assert!(chapter.text.starts_with("2019年5月20日，星期一。"));
        assert!(chapter.text.ends_with("是誤加嗎？"));
    }

    #[test]
    fn test_get_chapter2_content() {
        let document = visdom::Vis::load(CHAPTER2).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/35728").unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        assert_eq!(chapter.title, "第二章 前進,榮譽15");
        let chapter = novel.process_chapter(chapter);
        assert!(chapter.text.starts_with("當期的特訓學員在經過考核"));
        assert!(chapter.text.ends_with("“你們他媽的倒是帶上我啊。”"));
    }

    fn clean_text(html: &str) -> String {
        let document = visdom::Vis::load(html).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/48386").unwrap();
        let chapter = novel.get_chapter(&document, "1").unwrap();
        novel.process_chapter(chapter).text
    }

    /// 實際瀏覽器畫面：正文中插有 Google 廣告區塊與文中廣告連結
    #[test]
    fn test_remove_ads() {
        for (html, first, last) in [
            (CHAPTER_ADS, "六月的首都日漸炎熱。", ""),
            (
                CHAPTER_ADS2,
                "“熱誠女警都來了嗎？好囂張啊。”",
                "ps：，求一切~",
            ),
        ] {
            let text = clean_text(html);
            assert_eq!(text.lines().next(), Some(first));
            assert!(text.ends_with(last));
            for junk in [
                "探索",
                "尋找",
                "挑選暢銷好書",
                "深入瞭解",
                "職涯",
                "\u{a0}時間",
            ] {
                assert!(!text.contains(junk), "殘留 {junk}");
            }
        }
        assert!(clean_text(CHAPTER_ADS).contains("指了指上面的時間："));
    }

    /// 正文前多插一個 div 時仍要抓到正文
    #[test]
    fn test_extra_div_before_content() {
        let html = CHAPTER_ADS.replacen(
            r#"<div id="AllySite""#,
            r#"<div>廣告</div><div id="AllySite""#,
            1,
        );
        assert_ne!(html, CHAPTER_ADS);
        assert_eq!(clean_text(&html), clean_text(CHAPTER_ADS));
    }

    #[test]
    fn test_get_next_page() {
        let document = visdom::Vis::load(CHAPTER).unwrap();
        let novel = Hjwzw::new("https://tw.hjwzw.com/Book/Chapter/35728").unwrap();
        assert_eq!(novel.get_next_page(&document).unwrap(), None);
    }
}
