use std::cell::RefCell;
use std::rc::Rc;
use std::collections::HashSet;

use chrono::DateTime;
use lol_html::html_content::ContentType;
use lol_html::{doc_comments, element, rewrite_str, text, EndTagHandler, RewriteStrSettings};

const DROP: &str = "script, style, noscript, template, iframe, svg, form, nav, aside";

const BLOCKS: &str = "p, div, br, li, h1, h2, h3, h4, h5, h6, blockquote, pre, tr, figure, figcaption, section, article, header, footer, hr";

pub fn html_to_text(html: &str) -> String {
    let stripped = rewrite_str(
        html,
        RewriteStrSettings::new()
            .append_element_content_handler(element!(DROP, |el| {
                el.remove();
                Ok(())
            }))
            .append_element_content_handler(element!(BLOCKS, |el| {
                el.before("\n\n", ContentType::Text);
                if el.can_have_content() {
                    el.append("\n\n", ContentType::Text);
                }
                el.remove_and_keep_content();
                Ok(())
            }))
            .append_element_content_handler(element!("*", |el| {
                if !el.removed() {
                    el.remove_and_keep_content();
                }
                Ok(())
            }))
            .append_document_content_handler(doc_comments!(|c| {
                c.remove();
                Ok(())
            })),
    )
    .unwrap_or_else(|_| html.to_string());

    let decoded = html_escape::decode_html_entities(&stripped);
    normalise_whitespace(&decoded)
}

fn normalise_whitespace(text: &str) -> String {
    text.split("\n\n")
        .map(|para| para.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|para| !para.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn snippet(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let cut: String = flat.chars().take(max_chars).collect();
    let trimmed = match cut.rfind(' ') {
        Some(i) if i > max_chars / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", trimmed.trim_end_matches([',', '.', ';', ':', ' ']))
}

pub const FULL_TEXT_IN_FEED: &str = "full text in feed";

pub fn has_full_text(content_origin: &str, fetch_note: Option<&str>) -> bool {
    content_origin != "feed" || fetch_note == Some(FULL_TEXT_IN_FEED)
}

pub fn is_html(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|t| t.split(';').next())
        .map(|t| t.trim().to_ascii_lowercase())
        .is_some_and(|t| t == "text/html" || t == "application/xhtml+xml")
}

const READ_MORE: [&str; 6] = [
    "read the rest",
    "continue reading",
    "read more",
    "read full article",
    "read the full story",
    "keep reading",
];

const ELLIPSES: [&str; 4] = ["…", "...", "[…]", "[...]"];

pub fn needs_page(text: Option<&str>, max_chars: usize) -> bool {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return true;
    };
    let last = text.rsplit("\n\n").next().unwrap_or(text).trim().to_lowercase();
    text.chars().count() < max_chars
        || ELLIPSES.iter().any(|e| text.ends_with(e))
        || READ_MORE.iter().any(|p| last.starts_with(p))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchStatus {
    Ok,
    Excerpt,
    Blocked,
    Paywalled,
}

impl FetchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            FetchStatus::Ok => "ok",
            FetchStatus::Excerpt => "excerpt",
            FetchStatus::Blocked => "blocked",
            FetchStatus::Paywalled => "paywalled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ok" => Some(FetchStatus::Ok),
            "excerpt" => Some(FetchStatus::Excerpt),
            "blocked" => Some(FetchStatus::Blocked),
            "paywalled" => Some(FetchStatus::Paywalled),
            _ => None,
        }
    }
}

pub fn note(status: FetchStatus, http_status: u16, challenge: bool, removed: bool) -> Option<String> {
    match status {
        FetchStatus::Ok => None,
        _ if removed => Some("removed by publisher".into()),
        _ if challenge => Some("challenge page".into()),
        _ if !(200..300).contains(&http_status) => Some(format!("http {http_status}")),
        FetchStatus::Blocked => Some("page text shorter than feed".into()),
        FetchStatus::Paywalled => Some("paywall".into()),
        FetchStatus::Excerpt => Some("no more text on page".into()),
    }
}

const CHALLENGE_MARKERS: [&str; 8] = [
    "<title>just a moment",
    "<title>attention required",
    "<title>access denied",
    "cf-chl-",
    "challenge-platform",
    "g-recaptcha",
    "h-captcha",
    "are you a robot",
];

pub fn is_challenge(html: &str) -> bool {
    let head: String = html.chars().take(30_000).collect::<String>().to_lowercase();
    CHALLENGE_MARKERS.iter().any(|m| head.contains(m))
}

const PAYWALL_MIN_GAIN: f64 = 1.5;

pub fn judge(
    http_status: u16,
    challenge: bool,
    extracted_chars: usize,
    excerpt_chars: usize,
    source_paywalled: bool,
    removed: bool,
) -> FetchStatus {
    if matches!(http_status, 401 | 403 | 429) || challenge {
        return FetchStatus::Blocked;
    }
    if removed || !(200..300).contains(&http_status) {
        return FetchStatus::Excerpt;
    }
    if excerpt_chars > 0 && extracted_chars * 2 < excerpt_chars {
        return FetchStatus::Blocked;
    }
    let gain = extracted_chars as f64 / excerpt_chars.max(1) as f64;
    if source_paywalled && gain < PAYWALL_MIN_GAIN {
        return FetchStatus::Paywalled;
    }
    if extracted_chars <= excerpt_chars {
        return FetchStatus::Excerpt;
    }
    FetchStatus::Ok
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub text: String,
    pub author: Option<String>,
    pub published_at: Option<i64>,
    pub language: Option<String>,
    pub images: Vec<String>,
}

const SKIP: &str = "nav, aside, footer, header, form, script, style, noscript, figcaption, button";
const BLOCK: &str = "p, h2, h3, h4, blockquote";
const MIN_ARTICLE_CHARS: usize = 300;
const BOILERPLATE: [&str; 6] = ["advertisement", "advert", "subscribe", "share", "share this", "related"];

#[derive(Default)]
struct Para {
    raw: String,
    link_chars: usize,
    article: Option<usize>,
    skipped: bool,
}

const MAX_LINK_DENSITY: f64 = 0.8;

impl Para {
    fn is_link_list(&self) -> bool {
        let total = self.raw.chars().filter(|c| !c.is_whitespace()).count();
        total > 0 && self.link_chars as f64 / total as f64 > MAX_LINK_DENSITY
    }
}

#[derive(Default)]
struct Collect {
    skip_depth: usize,
    articles_seen: usize,
    article_stack: Vec<usize>,
    block_depth: usize,
    paras: Vec<Para>,
    meta: Vec<(String, String)>,
    lang: Option<String>,
    article_imgs: Vec<String>,
}

fn clean_para(raw: &str) -> String {
    html_escape::decode_html_entities(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn extract_page(html: &str, base_url: &str) -> Page {
    let state = Rc::new(RefCell::new(Collect::default()));
    let s8 = Rc::clone(&state);
    let (s1, s2, s3, s4, s5, s6, s7) = (
        Rc::clone(&state),
        Rc::clone(&state),
        Rc::clone(&state),
        Rc::clone(&state),
        Rc::clone(&state),
        Rc::clone(&state),
        Rc::clone(&state),
    );
    let result = rewrite_str(
        html,
        RewriteStrSettings::new()
            .append_element_content_handler(element!("html[lang]", move |el| {
                s1.borrow_mut().lang = el.get_attribute("lang");
                Ok(())
            }))
            .append_element_content_handler(element!("meta[content]", move |el| {
                let key = el
                    .get_attribute("property")
                    .or_else(|| el.get_attribute("name"))
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if let Some(content) = el.get_attribute("content") {
                    s2.borrow_mut().meta.push((key, content));
                }
                Ok(())
            }))
            .append_element_content_handler(element!(SKIP, move |el| {
                s3.borrow_mut().skip_depth += 1;
                let end = Rc::clone(&s3);
                let on_end: EndTagHandler<'static> = Box::new(move |_| {
                    let mut st = end.borrow_mut();
                    st.skip_depth = st.skip_depth.saturating_sub(1);
                    Ok(())
                });
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(on_end);
                }
                Ok(())
            }))
            .append_element_content_handler(element!("article", move |el| {
                {
                    let mut st = s4.borrow_mut();
                    st.articles_seen += 1;
                    let n = st.articles_seen;
                    st.article_stack.push(n);
                }
                let end = Rc::clone(&s4);
                let on_end: EndTagHandler<'static> = Box::new(move |_| {
                    end.borrow_mut().article_stack.pop();
                    Ok(())
                });
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(on_end);
                }
                Ok(())
            }))
            .append_element_content_handler(element!("article img[src]", move |el| {
                let mut st = s5.borrow_mut();
                if st.skip_depth == 0 {
                    if let Some(src) = el.get_attribute("src") {
                        st.article_imgs.push(src);
                    }
                }
                Ok(())
            }))
            .append_element_content_handler(element!(BLOCK, move |el| {
                {
                    let mut st = s6.borrow_mut();
                    let (skipped, article) = (st.skip_depth > 0, st.article_stack.last().copied());
                    st.block_depth += 1;
                    st.paras.push(Para { article, skipped, ..Para::default() });
                }
                let end = Rc::clone(&s6);
                let on_end: EndTagHandler<'static> = Box::new(move |_| {
                    let mut st = end.borrow_mut();
                    st.block_depth = st.block_depth.saturating_sub(1);
                    Ok(())
                });
                if let Some(handlers) = el.end_tag_handlers() {
                    handlers.push(on_end);
                }
                Ok(())
            }))
            .append_element_content_handler(text!("a", move |t| {
                let mut st = s8.borrow_mut();
                if st.block_depth > 0 {
                    if let Some(last) = st.paras.last_mut() {
                        last.link_chars += t.as_str().chars().filter(|c| !c.is_whitespace()).count();
                    }
                }
                Ok(())
            }))
            .append_element_content_handler(text!(BLOCK, move |t| {
                if let Some(last) = s7.borrow_mut().paras.last_mut() {
                    last.raw.push_str(t.as_str());
                }
                Ok(())
            })),
    );
    if result.is_err() {
        return Page::default();
    }
    let st = state.take();

    let paras: Vec<(String, Option<usize>)> = st
        .paras
        .into_iter()
        .filter(|p| !p.skipped && !p.is_link_list())
        .map(|p| (clean_para(&p.raw), p.article))
        .filter(|(p, _)| !p.is_empty() && !BOILERPLATE.contains(&p.to_lowercase().as_str()))
        .collect();
    let text = main_text(&paras);

    let meta = |keys: &[&str]| {
        keys.iter().find_map(|k| {
            st.meta
                .iter()
                .find(|(mk, v)| mk == k && !v.trim().is_empty())
                .map(|(_, v)| v.trim().to_string())
        })
    };
    let author = meta(&["author", "article:author", "parsely-author", "sailthru.author"])
        .filter(|a| !a.starts_with("http"))
        .and_then(|a| crate::feed::clean_author(&a))
        .map(|a| a.display_name);
    let published_at = meta(&["article:published_time", "og:published_time", "date", "pubdate"])
        .and_then(|d| DateTime::parse_from_rfc3339(&d).ok())
        .map(|d| d.timestamp());
    let language = st
        .lang
        .map(|l| l.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase())
        .filter(|l| l.len() == 2 || l.len() == 3);

    let mut seen = HashSet::new();
    let images = meta(&["og:image", "twitter:image"])
        .into_iter()
        .chain(st.article_imgs)
        .filter_map(|u| resolve(&u, base_url))
        .filter(|u| seen.insert(u.clone()))
        .take(MAX_IMAGES)
        .collect();

    Page { text, author, published_at, language, images }
}

fn main_text(paras: &[(String, Option<usize>)]) -> String {
    let article_text = |n: usize| join(paras.iter().filter(|(_, a)| *a == Some(n)).map(|(p, _)| p.as_str()));
    let best = paras
        .iter()
        .filter_map(|(_, a)| *a)
        .collect::<HashSet<usize>>()
        .into_iter()
        .map(article_text)
        .max_by_key(|t| t.chars().count())
        .filter(|t| t.chars().count() >= MIN_ARTICLE_CHARS);
    best.unwrap_or_else(|| join(trim_short_edges(paras.iter().map(|(p, _)| p.as_str()).collect())))
}

const EDGE_MIN_WORDS: usize = 8;

fn trim_short_edges(paras: Vec<&str>) -> impl Iterator<Item = &str> {
    let long = |p: &&str| p.split_whitespace().count() >= EDGE_MIN_WORDS;
    let start = paras.iter().position(long);
    let end = paras.iter().rposition(long);
    let range = match (start, end) {
        (Some(s), Some(e)) => s..e + 1,
        _ => 0..paras.len(),
    };
    paras.into_iter().skip(range.start).take(range.len())
}

fn join<'a>(paras: impl Iterator<Item = &'a str>) -> String {
    paras.collect::<Vec<_>>().join("\n\n")
}

const MAX_IMAGES: usize = 5;

fn resolve(href: &str, base: &str) -> Option<String> {
    url::Url::parse(base)
        .ok()?
        .join(href.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(String::from)
}

pub fn page_published(feed_published: i64, fetched_at: i64, page: Option<i64>) -> i64 {
    match page {
        Some(p) if feed_published >= fetched_at && p <= fetched_at && p > 0 => p,
        _ => feed_published,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_full_text_table() {
        let cases = [
            ("extracted", None, true),
            ("wayback", None, true),
            ("feed", Some(FULL_TEXT_IN_FEED), true),
            ("feed", Some("http 403"), false),
            ("feed", None, false),
        ];
        for (origin, note, expected) in cases {
            assert_eq!(has_full_text(origin, note), expected, "{origin} {note:?}");
        }
    }

    #[test]
    fn is_html_table() {
        let cases = [
            (Some("text/html"), true),
            (Some("text/html; charset=utf-8"), true),
            (Some("TEXT/HTML"), true),
            (Some("application/xhtml+xml"), true),
            (Some("application/pdf"), false),
            (Some("image/png"), false),
            (Some(""), false),
            (None, false),
        ];
        for (ct, expected) in cases {
            assert_eq!(is_html(ct), expected, "{ct:?}");
        }
    }

    #[test]
    fn needs_page_table() {
        let long = "word ".repeat(200);
        let cases = [
            (None, true),
            (Some(""), true),
            (Some("   "), true),
            (Some("Short summary."), true),
            (Some(long.as_str()), false),
            (Some(&*format!("{long}and more…")), true),
            (Some(&*format!("{long}and more...")), true),
            (Some(&*format!("{long}[…]")), true),
            (Some(&*format!("{long}\n\nRead the rest…")), true),
            (Some(&*format!("{long}\n\nContinue reading at Example")), true),
            (Some(&*format!("{long}\n\nThe post Foo appeared first on Bar.")), false),
        ];
        for (text, expected) in cases {
            assert_eq!(needs_page(text, 600), expected, "text: {:?}", text.map(|t| &t[t.len().saturating_sub(40)..]));
        }
    }

    #[test]
    fn judge_table() {
        use FetchStatus::*;
        let cases = [
            (200, false, 5000, 300, false, Ok),
            (200, false, 300, 300, false, Excerpt),
            (200, false, 100, 300, false, Blocked),
            (200, false, 0, 0, false, Excerpt),
            (200, false, 900, 0, false, Ok),
            (200, true, 5000, 300, false, Blocked),
            (403, false, 0, 300, false, Blocked),
            (401, false, 0, 300, false, Blocked),
            (429, false, 0, 300, false, Blocked),
            (404, false, 0, 300, false, Excerpt),
            (500, false, 0, 300, false, Excerpt),
            (200, false, 400, 300, true, Paywalled),
            (200, false, 5000, 300, true, Ok),
            (200, false, 100, 300, true, Blocked),
        ];
        for (status, challenge, extracted, excerpt, paywalled, expected) in cases {
            assert_eq!(
                judge(status, challenge, extracted, excerpt, paywalled, false),
                expected,
                "status {status} challenge {challenge} extracted {extracted} excerpt {excerpt} paywalled {paywalled}"
            );
        }
    }

    #[test]
    fn removed_page_is_never_ok() {
        use FetchStatus::*;
        let cases = [
            (200, false, 5000, 300, false, Excerpt),
            (200, false, 5000, 0, false, Excerpt),
            (404, false, 0, 300, false, Excerpt),
            (200, false, 5000, 300, true, Excerpt),
            (200, true, 5000, 300, false, Blocked),
        ];
        for (status, challenge, extracted, excerpt, paywalled, expected) in cases {
            assert_eq!(judge(status, challenge, extracted, excerpt, paywalled, true), expected, "status {status} challenge {challenge}");
        }
    }

    #[test]
    fn status_round_trip() {
        use FetchStatus::*;
        for st in [Ok, Excerpt, Blocked, Paywalled] {
            assert_eq!(FetchStatus::parse(st.as_str()), Some(st));
        }
        assert_eq!(FetchStatus::parse("nope"), None);
        assert_eq!(FetchStatus::parse(""), None);
    }

    #[test]
    fn note_table() {
        use FetchStatus::*;
        let cases = [
            (Ok, 200, false, false, None),
            (Blocked, 200, true, false, Some("challenge page")),
            (Blocked, 403, false, false, Some("http 403")),
            (Excerpt, 404, false, false, Some("http 404")),
            (Blocked, 200, false, false, Some("page text shorter than feed")),
            (Paywalled, 200, false, false, Some("paywall")),
            (Excerpt, 200, false, false, Some("no more text on page")),
            (Excerpt, 200, false, true, Some("removed by publisher")),
            (Excerpt, 404, false, true, Some("removed by publisher")),
            (Ok, 200, false, true, None),
        ];
        for (st, http, challenge, removed, expected) in cases {
            assert_eq!(note(st, http, challenge, removed).as_deref(), expected, "{st:?} {http} {challenge} {removed}");
        }
    }

    #[test]
    fn challenge_table() {
        let cases = [
            ("<html><head><title>Just a moment...</title></head></html>", true),
            ("<html><script src='/cdn-cgi/challenge-platform/x.js'></script></html>", true),
            ("<div class=\"g-recaptcha\"></div>", true),
            ("<html><head><title>Rates rise</title></head><body><p>text</p></body></html>", false),
            ("", false),
        ];
        for (html, expected) in cases {
            assert_eq!(is_challenge(html), expected, "html: {html:?}");
        }
    }

    const PAGE: &str = r#"<!doctype html>
<html lang="en-GB">
<head>
  <title>Rates rise</title>
  <meta property="og:image" content="/img/hero.jpg">
  <meta name="author" content="Jane  Doe">
  <meta property="article:published_time" content="2027-01-14T08:00:00Z">
</head>
<body>
  <header><p>Site header text</p></header>
  <nav><p>Home News Sport</p></nav>
  <article>
    <h2>The decision</h2>
    <p>The central bank raised rates by a quarter point on Wednesday, its third increase this year, citing inflation that has stayed above target for eighteen months.</p>
    <p>Officials said further increases were &quot;possible but not certain&quot;, and that they would watch wage data closely before the next meeting in March.</p>
    <aside><p>Related: earlier coverage</p></aside>
    <p>Advertisement</p>
    <img src="https://cdn.example.com/chart.png">
    <blockquote>We will do what it takes.</blockquote>
    <script>track()</script>
  </article>
  <footer><p>Copyright 2027</p></footer>
</body>
</html>"#;

    #[test]
    fn extract_page_article() {
        let page = extract_page(PAGE, "https://news.example.com/2027/rates");
        assert_eq!(
            page.text,
            "The decision\n\nThe central bank raised rates by a quarter point on Wednesday, its third increase this year, citing inflation that has stayed above target for eighteen months.\n\nOfficials said further increases were \"possible but not certain\", and that they would watch wage data closely before the next meeting in March.\n\nWe will do what it takes."
        );
        assert_eq!(page.author.as_deref(), Some("Jane Doe"));
        assert_eq!(page.published_at, Some(1_799_913_600));
        assert_eq!(page.language.as_deref(), Some("en"));
        assert_eq!(
            page.images,
            vec![
                "https://news.example.com/img/hero.jpg".to_string(),
                "https://cdn.example.com/chart.png".to_string()
            ]
        );
    }

    #[test]
    fn extract_page_without_article_uses_all_paragraphs() {
        let html = "<html><body><nav><p>menu</p></nav><div><p>One.</p><p>Two.</p></div><footer><p>foot</p></footer></body></html>";
        let page = extract_page(html, "https://example.com/a");
        assert_eq!(page.text, "One.\n\nTwo.");
        assert_eq!(page.author, None);
        assert_eq!(page.published_at, None);
        assert_eq!(page.language, None);
        assert!(page.images.is_empty());
    }

    #[test]
    fn extract_page_short_article_falls_back() {
        let html = "<html><body><article><p>Teaser.</p></article><div><p>Body paragraph one.</p><p>Body two.</p></div></body></html>";
        let page = extract_page(html, "https://example.com/a");
        assert_eq!(page.text, "Teaser.\n\nBody paragraph one.\n\nBody two.");
    }

    #[test]
    fn link_lists_dropped() {
        let html = r#"<div>
            <p>The minister said the plan would be reviewed next spring, according to <a href="/x">a statement</a> released on Monday.</p>
            <p><a href="/a">STAT Plus: FDA approves a drug for a rare stomach cancer today</a></p>
            <h3><a href="/b">RFK Jr. weighs in on plan to detonate toxic material in Iowa</a></h3>
            <p>A second paragraph of ordinary reporting continues the story with more detail here.</p>
        </div>"#;
        let page = extract_page(html, "https://example.com/");
        assert_eq!(
            page.text,
            "The minister said the plan would be reviewed next spring, according to a statement released on Monday.

A second paragraph of ordinary reporting continues the story with more detail here."
        );
    }

    #[test]
    fn trim_short_edges_table() {
        let long = "this paragraph has more than eight words in it";
        let cases: [(Vec<&str>, Vec<&str>); 5] = [
            (vec![], vec![]),
            (vec!["By Jane", long, "Short quote.", long, "Related", "Subscriber Picks"], vec![long, "Short quote.", long]),
            (vec![long], vec![long]),
            (vec!["short", "also short"], vec!["short", "also short"]),
            (vec!["short", long], vec![long]),
        ];
        for (input, expected) in cases {
            assert_eq!(trim_short_edges(input.clone()).collect::<Vec<_>>(), expected, "{input:?}");
        }
    }

    #[test]
    fn extract_page_teaser_articles_do_not_win() {
        let teasers: String = (0..11)
            .map(|i| format!("<article><p>Related story number {i} with a short teaser line here.</p></article>"))
            .collect();
        let html = format!(
            "<html><body><div class=\"entry\"><p>Body one is the real story text, told at proper length.</p><p>Body two continues it with more detail about what happened.</p></div>{teasers}</body></html>"
        );
        let page = extract_page(&html, "https://example.com/a");
        assert!(page.text.starts_with("Body one is the real story text, told at proper length.

Body two continues it with more detail about what happened."));
    }

    #[test]
    fn extract_page_picks_largest_article() {
        let long = "Main body sentence that goes on for a while. ".repeat(10);
        let html = format!(
            "<article><p>Teaser.</p></article><article><p>{long}</p><p>More main body.</p></article><article><p>Other teaser.</p></article>"
        );
        let page = extract_page(&html, "https://example.com/a");
        assert_eq!(page.text, format!("{}

More main body.", long.trim()));
    }

    #[test]
    fn extract_page_nested_blocks_not_duplicated() {
        let html = "<div><blockquote><p>Quoted line.</p></blockquote><p>After.</p></div>";
        assert_eq!(extract_page(html, "https://example.com/").text, "Quoted line.

After.");
    }

    #[test]
    fn extract_page_empty_and_garbage() {
        assert_eq!(extract_page("", "https://example.com/").text, "");
        assert_eq!(extract_page("not html at all", "https://example.com/").text, "");
        let p = extract_page(r#"<meta name="author" content="https://example.com/staff/jane">"#, "https://example.com/");
        assert_eq!(p.author, None);
    }

    #[test]
    fn page_published_table() {
        let fetched = 1_800_000_000;
        let cases = [
            (fetched - 3600, Some(fetched - 7200), fetched - 3600),
            (fetched, Some(fetched - 7200), fetched - 7200),
            (fetched, Some(fetched + 7200), fetched),
            (fetched, Some(0), fetched),
            (fetched, None, fetched),
        ];
        for (feed, page, expected) in cases {
            assert_eq!(page_published(feed, fetched, page), expected, "feed {feed} page {page:?}");
        }
    }

    #[test]
    fn html_to_text_table() {
        let cases = [
            ("", ""),
            ("plain text", "plain text"),
            ("AT&T", "AT&T"),
            ("Tom &amp; Jerry", "Tom & Jerry"),
            ("it&#8217;s &quot;fine&quot;", "it\u{2019}s \"fine\""),
            ("<p>One.</p><p>Two.</p>", "One.\n\nTwo."),
            ("<p>  lots \n of   space </p>", "lots of space"),
            ("<b>bold</b> and <a href='x'>link</a>", "bold and link"),
            ("line<br>break", "line\n\nbreak"),
            ("<p>keep</p><script>evil()</script>", "keep"),
            ("<style>p{}</style><p>keep</p>", "keep"),
            ("<!-- hidden --><p>shown</p>", "shown"),
            ("<ul><li>a</li><li>b</li></ul>", "a\n\nb"),
            ("<p>Россия &mdash; 中国</p>", "Россия — 中国"),
            ("&lt;script&gt; is escaped text", "<script> is escaped text"),
        ];
        for (input, expected) in cases {
            assert_eq!(html_to_text(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn snippet_table() {
        let cases = [
            ("", 10, ""),
            ("short", 10, "short"),
            ("exactly10!", 10, "exactly10!"),
            ("one two three four five", 12, "one two…"),
            ("para one.\n\npara two", 100, "para one. para two"),
            ("averyveryverylongword", 5, "avery…"),
            ("Россия и Китай", 8, "Россия…"),
        ];
        for (input, max, expected) in cases {
            assert_eq!(snippet(input, max), expected, "input: {input:?} max {max}");
        }
    }
}
