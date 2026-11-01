use serde::Deserialize;

use crate::synth::Synthesis;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    AsIs,
    OriginalFirst,
    TranslatedFirst,
}

pub const TARGET: &str = "en";

pub fn display(language: Option<&str>) -> Display {
    match language {
        None | Some("en") | Some("und") => Display::AsIs,
        Some("ru") => Display::OriginalFirst,
        Some(_) => Display::TranslatedFirst,
    }
}

pub fn show_translation(language: Option<&str>, view: Option<&str>) -> bool {
    match display(language) {
        Display::AsIs => false,
        Display::OriginalFirst => view == Some("en"),
        Display::TranslatedFirst => view != Some("orig"),
    }
}

pub fn toggle(language: Option<&str>, translated: bool) -> Option<(&'static str, &'static str)> {
    match (display(language), translated) {
        (Display::AsIs, _) => None,
        (_, true) => Some(("orig", "original")),
        (_, false) => Some(("en", "english")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunked {
    pub texts: Vec<String>,
    pub truncated: bool,
}

pub fn article_texts(title: &str, body: &str, max_chars: usize) -> Chunked {
    let mut texts = vec![title.trim().to_string()];
    let mut used = texts[0].chars().count();
    let mut truncated = false;
    for p in body.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let len = p.chars().count();
        if used + len > max_chars && texts.len() > 1 {
            truncated = true;
            break;
        }
        used += len;
        texts.push(p.to_string());
    }
    Chunked { texts, truncated }
}

pub fn synthesis_texts(s: &Synthesis) -> Vec<String> {
    std::iter::once(s.headline.clone())
        .chain(s.segments.iter().flat_map(|seg| seg.text.iter().cloned().chain(seg.claims.iter().map(|c| c.text.clone()))))
        .collect()
}

pub fn with_texts(s: &Synthesis, texts: &[String]) -> Option<Synthesis> {
    if texts.len() != synthesis_texts(s).len() {
        return None;
    }
    let mut it = texts.iter().cloned();
    let headline = it.next()?;
    let mut segments = s.segments.clone();
    for seg in &mut segments {
        if seg.text.is_some() {
            seg.text = Some(it.next()?);
        }
        for claim in &mut seg.claims {
            claim.text = it.next()?;
        }
    }
    Some(Synthesis { headline, segments, language: Some(TARGET.to_string()), ..s.clone() })
}

pub const SYSTEM: &str = "You translate news text into English. You receive a JSON object {\"texts\": [...]} and reply with \
JSON {\"texts\": [...]} containing exactly one English translation per input string, in the same order. \
Translate faithfully: keep names, numbers, quotations and attributions; do not summarise, merge, split, explain or add anything. \
If a string is already English, return it unchanged.";

pub fn user_prompt(texts: &[String]) -> String {
    serde_json::json!({ "texts": texts }).to_string()
}

#[derive(Deserialize)]
struct Reply {
    texts: Vec<String>,
}

pub fn parse(reply: &str, expected: usize) -> Result<Vec<String>, String> {
    let trimmed = reply.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    let parsed: Reply = serde_json::from_str(trimmed).map_err(|e| format!("not the expected JSON: {e}"))?;
    if parsed.texts.len() != expected {
        return Err(format!("expected {expected} translations, got {}", parsed.texts.len()));
    }
    if parsed.texts.iter().any(|t| t.trim().is_empty()) {
        return Err("a translation was empty".into());
    }
    Ok(parsed.texts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Claim, Segment};

    #[test]
    fn display_table() {
        let cases = [
            (None, Display::AsIs),
            (Some("en"), Display::AsIs),
            (Some("und"), Display::AsIs),
            (Some("ru"), Display::OriginalFirst),
            (Some("zh"), Display::TranslatedFirst),
            (Some("uk"), Display::TranslatedFirst),
        ];
        for (lang, expected) in cases {
            assert_eq!(display(lang), expected, "{lang:?}");
        }
    }

    #[test]
    fn show_and_toggle_table() {
        let cases = [
            (Some("en"), None, false, None),
            (Some("en"), Some("en"), false, None),
            (Some("ru"), None, false, Some(("en", "english"))),
            (Some("ru"), Some("en"), true, Some(("orig", "original"))),
            (Some("ru"), Some("orig"), false, Some(("en", "english"))),
            (Some("zh"), None, true, Some(("orig", "original"))),
            (Some("zh"), Some("orig"), false, Some(("en", "english"))),
            (Some("zh"), Some("junk"), true, Some(("orig", "original"))),
        ];
        for (lang, view, shown, link) in cases {
            assert_eq!(show_translation(lang, view), shown, "{lang:?} {view:?}");
            assert_eq!(toggle(lang, shown), link, "{lang:?} {view:?}");
        }
    }

    #[test]
    fn article_texts_cap_by_paragraph() {
        let body = "one\n\n\n\ntwo two\n\nthree three three";
        assert_eq!(article_texts(" T ", body, 1000), Chunked { texts: vec!["T".into(), "one".into(), "two two".into(), "three three three".into()], truncated: false });
        let capped = article_texts("T", body, 11);
        assert_eq!(capped.texts, vec!["T", "one", "two two"]);
        assert!(capped.truncated);
        let first_always = article_texts("T", "a very long first paragraph", 3);
        assert_eq!(first_always.texts.len(), 2);
        assert_eq!(article_texts("T", "", 10).texts, vec!["T"]);
    }

    fn synthesis() -> Synthesis {
        Synthesis {
            headline: "Заголовок".into(),
            segments: vec![
                Segment { id: "g1".into(), kind: None, text: Some("Первый".into()), sources: vec!["S1".into()], claims: vec![] },
                Segment {
                    id: "g2".into(),
                    kind: Some("conflict".into()),
                    text: None,
                    sources: vec![],
                    claims: vec![
                        Claim { text: "12".into(), sources: vec!["S1".into()] },
                        Claim { text: "4".into(), sources: vec!["S2".into()] },
                    ],
                },
            ],
            quotes: vec![],
            primary_link: Some("S1".into()),
            language: Some("ru".into()),
        }
    }

    #[test]
    fn synthesis_round_trip_keeps_structure() {
        let s = synthesis();
        let texts = synthesis_texts(&s);
        assert_eq!(texts, vec!["Заголовок", "Первый", "12", "4"]);
        let english: Vec<String> = ["Headline", "First", "twelve", "four"].iter().map(|x| x.to_string()).collect();
        let t = with_texts(&s, &english).expect("same count");
        assert_eq!(t.headline, "Headline");
        assert_eq!(t.segments[0].text.as_deref(), Some("First"));
        assert_eq!(t.segments[1].claims[1].text, "four");
        assert_eq!(t.segments[1].claims[1].sources, vec!["S2"]);
        assert_eq!(t.language.as_deref(), Some("en"));
        assert_eq!(t.primary_link, s.primary_link);
        assert!(with_texts(&s, &english[..3]).is_none());
    }

    #[test]
    fn parse_table() {
        assert_eq!(parse(r#"{"texts": ["a", "b"]}"#, 2), Ok(vec!["a".to_string(), "b".to_string()]));
        assert_eq!(parse("```json\n{\"texts\": [\"a\"]}\n```", 1), Ok(vec!["a".to_string()]));
        assert!(matches!(parse(r#"{"texts": ["a"]}"#, 2), Err(e) if e.contains("expected 2")));
        assert!(parse(r#"{"texts": ["a", " "]}"#, 2).is_err());
        assert!(parse("nope", 1).is_err());
        assert!(user_prompt(&["x\"y".to_string()]).contains(r#""x\"y""#));
    }
}
