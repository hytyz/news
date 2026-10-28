use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub text: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<Claim>,
}

impl Segment {
    pub fn is_conflict(&self) -> bool {
        self.kind.as_deref() == Some("conflict")
    }

    pub fn cited(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self
            .sources
            .iter()
            .chain(self.claims.iter().flat_map(|c| c.sources.iter()))
            .map(String::as_str)
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub segment: String,
    pub text: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Synthesis {
    pub headline: String,
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub quotes: Vec<Quote>,
    #[serde(default)]
    pub primary_link: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDoc {
    pub id: String,
    pub article_id: i64,
    pub outlet: String,
    pub labels: Vec<String>,
    pub language: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    EmptyHeadline,
    NoSegments,
    DuplicateSegment(String),
    EmptySegment(String),
    NoSources(String),
    UnknownSource(String, String),
    TooLong(String, usize),
    ConflictNeedsClaims(String),
    ClaimWithoutSources(String),
    QuoteForUnknownSegment(String),
    QuoteSourceNotCited(String, String),
    QuoteNotVerbatim(String, String),
    InlineQuoteNotFound(String, String),
    HeadlineQuoteNotFound(String),
    UnknownPrimary(String),
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Violation::EmptyHeadline => write!(f, "headline is empty"),
            Violation::NoSegments => write!(f, "there are no segments"),
            Violation::DuplicateSegment(id) => write!(f, "segment id {id} is used twice"),
            Violation::EmptySegment(id) => write!(f, "segment {id} has no text"),
            Violation::NoSources(id) => write!(f, "segment {id} cites no source"),
            Violation::UnknownSource(id, s) => write!(f, "segment {id} cites {s}, which was not provided"),
            Violation::TooLong(id, n) => write!(f, "segment {id} has {n} words; split it"),
            Violation::ConflictNeedsClaims(id) => write!(f, "conflict {id} needs at least two claims"),
            Violation::ClaimWithoutSources(id) => write!(f, "a claim in conflict {id} cites no source"),
            Violation::QuoteForUnknownSegment(id) => write!(f, "a quote refers to unknown segment {id}"),
            Violation::QuoteSourceNotCited(id, s) => write!(f, "a quote in {id} is attributed to {s}, which that segment does not cite"),
            Violation::QuoteNotVerbatim(s, q) => write!(f, "quote \"{q}\" does not appear word for word in {s}"),
            Violation::InlineQuoteNotFound(id, q) => write!(f, "segment {id} quotes \"{q}\", which no cited source contains word for word"),
            Violation::HeadlineQuoteNotFound(q) => write!(f, "the headline quotes \"{q}\", which no source contains word for word"),
            Violation::UnknownPrimary(s) => write!(f, "primary_link {s} was not provided"),
        }
    }
}

pub fn normalize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{00AB}' | '\u{00BB}' => '"',
            '\u{2018}' | '\u{2019}' | '\u{201A}' => '\'',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const EDGE_PUNCTUATION: [char; 8] = ['.', ',', ';', ':', '!', '?', '\u{2026}', ' '];

pub fn quote_core(quote: &str) -> String {
    normalize(quote).trim_matches(&EDGE_PUNCTUATION[..]).to_string()
}

fn contains_quote(source_text: &str, quote: &str) -> bool {
    let core = quote_core(quote);
    !core.is_empty() && normalize(source_text).contains(&core)
}

fn double_quoted(normalized: &str) -> Vec<String> {
    normalized
        .split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, q)| q.to_string())
        .collect()
}

fn single_quoted(normalized: &str) -> Vec<String> {
    let chars: Vec<char> = normalized.chars().collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    let mut found = Vec::new();
    let mut open: Option<usize> = None;
    for (i, c) in chars.iter().enumerate() {
        if *c != '\'' {
            continue;
        }
        let before = i.checked_sub(1).and_then(|j| chars.get(j));
        let after = chars.get(i + 1);
        match open {
            None if !word(before) && word(after) => open = Some(i),
            Some(start) if !word(after) && before.is_some_and(|b| !b.is_whitespace()) => {
                found.push(chars[start + 1..i].iter().collect());
                open = None;
            }
            _ => {}
        }
    }
    found
}

fn inline_quotes(text: &str) -> Vec<String> {
    let normalized = normalize(text);
    double_quoted(&normalized)
        .into_iter()
        .chain(single_quoted(&normalized))
        .map(|q| quote_core(&q))
        .filter(|q| q.chars().count() >= 2)
        .collect()
}

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

pub fn validate(s: &Synthesis, sources: &[SourceDoc], max_words: usize) -> Vec<Violation> {
    let known = |id: &str| sources.iter().any(|d| d.id == id);
    let text_of = |id: &str| sources.iter().find(|d| d.id == id).map(|d| d.text.clone());
    let mut v = Vec::new();
    if s.headline.trim().is_empty() {
        v.push(Violation::EmptyHeadline);
    }
    for q in inline_quotes(&s.headline) {
        if !sources.iter().any(|d| contains_quote(&d.text, &q)) {
            v.push(Violation::HeadlineQuoteNotFound(q));
        }
    }
    if s.segments.is_empty() {
        v.push(Violation::NoSegments);
    }
    let mut seen: Vec<&str> = Vec::new();
    for seg in &s.segments {
        if seen.contains(&seg.id.as_str()) {
            v.push(Violation::DuplicateSegment(seg.id.clone()));
        }
        seen.push(&seg.id);
        let cited = seg.cited();
        cited
            .iter()
            .filter(|c| !known(c))
            .for_each(|c| v.push(Violation::UnknownSource(seg.id.clone(), c.to_string())));
        if seg.is_conflict() {
            if seg.claims.len() < 2 {
                v.push(Violation::ConflictNeedsClaims(seg.id.clone()));
            }
            for claim in &seg.claims {
                if claim.sources.is_empty() {
                    v.push(Violation::ClaimWithoutSources(seg.id.clone()));
                }
                if words(&claim.text) > max_words {
                    v.push(Violation::TooLong(seg.id.clone(), words(&claim.text)));
                }
                for q in inline_quotes(&claim.text) {
                    if !claim.sources.iter().filter_map(|c| text_of(c)).any(|t| contains_quote(&t, &q)) {
                        v.push(Violation::InlineQuoteNotFound(seg.id.clone(), q));
                    }
                }
            }
        } else {
            let text = seg.text.as_deref().unwrap_or("");
            if text.trim().is_empty() {
                v.push(Violation::EmptySegment(seg.id.clone()));
            }
            if seg.sources.is_empty() {
                v.push(Violation::NoSources(seg.id.clone()));
            }
            if words(text) > max_words {
                v.push(Violation::TooLong(seg.id.clone(), words(text)));
            }
            for q in inline_quotes(text) {
                if !seg.sources.iter().filter_map(|c| text_of(c)).any(|t| contains_quote(&t, &q)) {
                    v.push(Violation::InlineQuoteNotFound(seg.id.clone(), q));
                }
            }
        }
    }
    for quote in &s.quotes {
        match s.segments.iter().find(|seg| seg.id == quote.segment) {
            None => v.push(Violation::QuoteForUnknownSegment(quote.segment.clone())),
            Some(seg) if !seg.cited().contains(&quote.source.as_str()) => {
                v.push(Violation::QuoteSourceNotCited(quote.segment.clone(), quote.source.clone()))
            }
            Some(_) => {}
        }
        let found = text_of(&quote.source).is_some_and(|t| contains_quote(&t, &quote.text));
        if !found {
            v.push(Violation::QuoteNotVerbatim(quote.source.clone(), quote.text.clone()));
        }
    }
    if let Some(p) = s.primary_link.as_deref().filter(|p| !known(p)) {
        v.push(Violation::UnknownPrimary(p.to_string()));
    }
    v
}

pub fn parse(reply: &str) -> Result<Synthesis, String> {
    let start = reply.find('{').ok_or("no JSON object in reply")?;
    let end = reply.rfind('}').ok_or("no JSON object in reply")?;
    if end <= start {
        return Err("no JSON object in reply".into());
    }
    serde_json::from_str(&reply[start..=end]).map_err(|e| format!("invalid JSON: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub article_id: i64,
    pub outlet: String,
    pub labels: Vec<String>,
    pub language: Option<String>,
    pub primary: bool,
    pub full_text: bool,
    pub usable: bool,
    pub text: String,
}

const CHARS_PER_TOKEN: usize = 4;

fn trim_to(text: &str, max_chars: usize) -> String {
    let flat: Vec<&str> = text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()).collect();
    let mut out = String::new();
    for p in flat {
        let extra = if out.is_empty() { p.chars().count() } else { p.chars().count() + 2 };
        if out.chars().count() + extra > max_chars {
            if out.is_empty() {
                let cut: String = p.chars().take(max_chars).collect();
                out = cut.rfind(' ').map_or(cut.clone(), |i| cut[..i].to_string());
            }
            break;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(p);
    }
    out
}

pub fn select_sources(candidates: &[Candidate], keep_ids: &[(String, i64)], max_sources: usize, tokens_each: usize) -> Vec<SourceDoc> {
    let mut usable: Vec<&Candidate> = candidates.iter().filter(|c| c.usable && !c.text.trim().is_empty()).collect();
    usable.sort_by(|a, b| {
        (b.primary, b.full_text, b.text.len(), std::cmp::Reverse(b.article_id))
            .cmp(&(a.primary, a.full_text, a.text.len(), std::cmp::Reverse(a.article_id)))
    });
    usable.truncate(max_sources);
    let mut next = keep_ids
        .iter()
        .filter_map(|(id, _)| id.strip_prefix('S').and_then(|n| n.parse::<usize>().ok()))
        .max()
        .unwrap_or(0);
    usable
        .into_iter()
        .map(|c| {
            let id = keep_ids
                .iter()
                .find(|(_, a)| *a == c.article_id)
                .map(|(id, _)| id.clone())
                .unwrap_or_else(|| {
                    next += 1;
                    format!("S{next}")
                });
            SourceDoc {
                id,
                article_id: c.article_id,
                outlet: c.outlet.clone(),
                labels: c.labels.clone(),
                language: c.language.clone(),
                text: trim_to(&c.text, tokens_each * CHARS_PER_TOKEN),
            }
        })
        .collect()
}

pub fn output_language(sources: &[SourceDoc]) -> &'static str {
    if !sources.is_empty() && sources.iter().all(|s| s.language.as_deref() == Some("ru")) {
        "ru"
    } else {
        "en"
    }
}

pub fn source_hash(sources: &[SourceDoc]) -> String {
    let mut ids: Vec<i64> = sources.iter().map(|s| s.article_id).collect();
    ids.sort_unstable();
    let joined = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    Sha256::digest(joined.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn system_prompt(max_words: usize) -> String {
    format!(
        "You combine news reports about one event into a single cited summary. Reply with JSON only, no prose, in exactly this shape:\n\
{{\"headline\": string, \"segments\": [{{\"id\": \"g1\", \"text\": string, \"sources\": [\"S1\"]}}, {{\"id\": \"g2\", \"kind\": \"conflict\", \"claims\": [{{\"text\": string, \"sources\": [\"S1\"]}}, {{\"text\": string, \"sources\": [\"S2\"]}}]}}], \"quotes\": [{{\"segment\": \"g1\", \"text\": string, \"source\": \"S1\"}}], \"primary_link\": \"S1\", \"language\": string}}\n\n\
Rules:\n\
- Include each distinct fact once, and attach every source that states it. Use only the source ids given.\n\
- Never add facts, numbers, names or context that are not in the sources.\n\
- Keep attributions (\"police said\", \"according to the ministry\").\n\
- When sources contradict each other about a fact, write a conflict segment with one claim per position and the sources for each. Do not use conflict segments for opposing statements by people in the story; report those as ordinary attributed facts.\n\
- Anything in quotation marks must be copied word for word from a source the segment cites, and listed in quotes.\n\
- Each segment or claim is at most {max_words} words. Order segments from most to least important.\n\
- Mark opinion as opinion. Content from state media or state-aligned outlets keeps its attribution.\n\
- primary_link is the most authoritative source: an official or primary source if present, otherwise the most complete report."
    )
}

pub fn user_prompt(sources: &[SourceDoc], language: &str, previous: Option<&Synthesis>) -> String {
    let docs: String = sources
        .iter()
        .map(|s| {
            let labels = if s.labels.is_empty() { String::new() } else { format!(" [{}]", s.labels.join(", ")) };
            format!("{} — {}{}:\n{}\n\n", s.id, s.outlet, labels, s.text)
        })
        .collect();
    let previous = previous
        .and_then(|p| serde_json::to_string(p).ok())
        .map(|p| format!("Previous version shown to the reader (keep its segment ids for facts that are unchanged; give new facts new ids):\n{p}\n\n"))
        .unwrap_or_default();
    format!("Write the summary in language \"{language}\".\n\n{previous}Sources:\n\n{docs}")
}

pub fn retry_prompt(user: &str, reasons: &[String]) -> String {
    let list: String = reasons.iter().map(|r| format!("- {r}\n")).collect();
    format!("{user}\nYour previous reply was rejected for these reasons. Fix every one and reply with the full JSON again:\n{list}")
}

pub fn new_segment_ids(previous: Option<&Synthesis>, next: &Synthesis, new_sources: &[String]) -> Vec<String> {
    let Some(prev) = previous else {
        return Vec::new();
    };
    let old_texts: Vec<String> = prev
        .segments
        .iter()
        .flat_map(|s| s.text.iter().cloned().chain(s.claims.iter().map(|c| c.text.clone())))
        .map(|t| normalize(&t))
        .collect();
    next.segments
        .iter()
        .filter(|s| {
            let texts: Vec<String> = s.text.iter().cloned().chain(s.claims.iter().map(|c| c.text.clone())).map(|t| normalize(&t)).collect();
            let unseen = texts.iter().any(|t| !old_texts.contains(t));
            let cites_new = s.cited().iter().any(|c| new_sources.iter().any(|n| n == c));
            unseen || cites_new
        })
        .map(|s| s.id.clone())
        .collect()
}

pub fn usable_text(source_paywalled: bool, content_origin: &str, has_text: bool) -> bool {
    has_text && (!source_paywalled || content_origin == "feed")
}

pub fn is_updated(last_seen_version: Option<i64>, latest_version: Option<i64>) -> bool {
    matches!((last_seen_version, latest_version), (Some(seen), Some(latest)) if latest > seen)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Skip,
    Wait,
    HeadlineOnly,
    Synthesize,
}

pub struct PlanInput<'a> {
    pub on_page: bool,
    pub usable_sources: usize,
    pub total_sources: usize,
    pub age_hours: f64,
    pub paywall_wait_hours: f64,
    pub current_hash: &'a str,
    pub latest_hash: Option<&'a str>,
}

pub fn plan(p: &PlanInput<'_>) -> Plan {
    if !p.on_page || p.latest_hash == Some(p.current_hash) {
        return Plan::Skip;
    }
    match (p.usable_sources, p.total_sources) {
        (0, _) if p.age_hours < p.paywall_wait_hours => Plan::Wait,
        (0, _) => Plan::HeadlineOnly,
        (1, _) => Plan::Skip,
        _ => Plan::Synthesize,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(id: &str, text: &str) -> SourceDoc {
        SourceDoc {
            id: id.into(),
            article_id: id[1..].parse().unwrap_or(0),
            outlet: format!("outlet {id}"),
            labels: vec![],
            language: Some("en".into()),
            text: text.into(),
        }
    }

    fn docs() -> Vec<SourceDoc> {
        vec![
            doc("S1", "Police said 12 people were injured. The mayor said \u{201C}we will rebuild\u{201D} on Monday."),
            doc("S2", "Officials reported that 4 people were injured in the blast."),
        ]
    }

    fn fact(id: &str, text: &str, sources: &[&str]) -> Segment {
        Segment { id: id.into(), kind: None, text: Some(text.into()), sources: sources.iter().map(|s| s.to_string()).collect(), claims: vec![] }
    }

    fn good() -> Synthesis {
        Synthesis {
            headline: "Blast injures several".into(),
            segments: vec![
                fact("g1", "The mayor said \"we will rebuild\".", &["S1"]),
                Segment {
                    id: "g2".into(),
                    kind: Some("conflict".into()),
                    text: None,
                    sources: vec![],
                    claims: vec![
                        Claim { text: "12 people were injured".into(), sources: vec!["S1".into()] },
                        Claim { text: "4 people were injured".into(), sources: vec!["S2".into()] },
                    ],
                },
            ],
            quotes: vec![Quote { segment: "g1".into(), text: "we will rebuild".into(), source: "S1".into() }],
            primary_link: Some("S1".into()),
            language: Some("en".into()),
        }
    }

    #[test]
    fn valid_synthesis_passes() {
        assert_eq!(validate(&good(), &docs(), 60), vec![]);
    }

    #[test]
    fn inline_quotes_table() {
        let cases: [(&str, &[&str]); 9] = [
            ("no quotes here", &[]),
            ("he said \"we will rebuild\" today", &["we will rebuild"]),
            ("he said \u{2018}we will rebuild\u{2019} today", &["we will rebuild"]),
            ("he said 'we will rebuild.' today", &["we will rebuild"]),
            ("we don't know and it isn't clear", &[]),
            ("the workers' union and the ministers' office", &[]),
            ("she said \u{2018}we don\u{2019}t give up\u{2019}", &["we don't give up"]),
            ("'one' and 'two words'", &["one", "two words"]),
            ("'x' is too short", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(inline_quotes(text), expected.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{text}");
        }
    }

    #[test]
    fn single_quoted_fabrication_is_rejected() {
        let mut s = good();
        s.segments[0] = fact("g1", "The mayor said \u{2018}we will never surrender\u{2019}.", &["S1"]);
        s.quotes.clear();
        assert!(validate(&s, &docs(), 60).contains(&Violation::InlineQuoteNotFound("g1".into(), "we will never surrender".into())));

        let mut s = good();
        s.segments[0] = fact("g1", "The mayor said \u{2018}we will rebuild\u{2019} on Monday.", &["S1"]);
        assert_eq!(validate(&s, &docs(), 60), vec![]);
    }

    #[test]
    fn headline_quotes_must_come_from_a_source() {
        let mut s = good();
        s.headline = "Mayor: \u{2018}we will rebuild\u{2019}".into();
        assert_eq!(validate(&s, &docs(), 60), vec![]);
        s.headline = "Mayor: \u{2018}we surrender\u{2019}".into();
        assert_eq!(validate(&s, &docs(), 60), vec![Violation::HeadlineQuoteNotFound("we surrender".into())]);
    }

    #[test]
    fn rejects_fabrications() {
        let mut s = good();
        s.quotes[0].text = "we will rebuild stronger".into();
        assert!(validate(&s, &docs(), 60).contains(&Violation::QuoteNotVerbatim("S1".into(), "we will rebuild stronger".into())));

        let mut s = good();
        s.segments[0] = fact("g1", "The mayor said \"we surrender\".", &["S1"]);
        assert!(validate(&s, &docs(), 60).contains(&Violation::InlineQuoteNotFound("g1".into(), "we surrender".into())));

        let mut s = good();
        s.segments[0].sources = vec!["S9".into()];
        let v = validate(&s, &docs(), 60);
        assert!(v.contains(&Violation::UnknownSource("g1".into(), "S9".into())));

        let mut s = good();
        s.quotes[0].source = "S2".into();
        let v = validate(&s, &docs(), 60);
        assert!(v.contains(&Violation::QuoteSourceNotCited("g1".into(), "S2".into())));
        assert!(v.contains(&Violation::QuoteNotVerbatim("S2".into(), "we will rebuild".into())));
    }

    #[test]
    fn rejects_structure_problems() {
        let mut s = good();
        s.headline = " ".into();
        s.segments.push(fact("g1", "dup", &["S1"]));
        s.segments.push(fact("g3", "", &[]));
        s.segments.push(fact("g4", &"word ".repeat(61), &["S1"]));
        s.segments.push(Segment { id: "g5".into(), kind: Some("conflict".into()), text: None, sources: vec![], claims: vec![Claim { text: "x".into(), sources: vec![] }] });
        s.quotes.push(Quote { segment: "g9".into(), text: "Police".into(), source: "S1".into() });
        s.primary_link = Some("S7".into());
        let v = validate(&s, &docs(), 60);
        for expected in [
            Violation::EmptyHeadline,
            Violation::DuplicateSegment("g1".into()),
            Violation::EmptySegment("g3".into()),
            Violation::NoSources("g3".into()),
            Violation::TooLong("g4".into(), 61),
            Violation::ConflictNeedsClaims("g5".into()),
            Violation::ClaimWithoutSources("g5".into()),
            Violation::QuoteForUnknownSegment("g9".into()),
            Violation::UnknownPrimary("S7".into()),
        ] {
            assert!(v.contains(&expected), "missing {expected:?} in {v:?}");
        }
        let empty = Synthesis { headline: "h".into(), segments: vec![], quotes: vec![], primary_link: None, language: None };
        assert_eq!(validate(&empty, &docs(), 60), vec![Violation::NoSegments]);
    }

    #[test]
    fn edge_punctuation_ignored_but_words_must_match() {
        let src = vec![doc(
            "S1",
            "\u{201C}FIFA is working closely with the relevant authorities, including law enforcement,\u{201D} a spokesperson said.",
        )];
        let mut s = good();
        s.segments = vec![fact(
            "g1",
            "FIFA said it is \"working closely with the relevant authorities, including law enforcement.\"",
            &["S1"],
        )];
        s.quotes = vec![Quote { segment: "g1".into(), text: "including law enforcement.".into(), source: "S1".into() }];
        s.primary_link = Some("S1".into());
        assert_eq!(validate(&s, &src, 60), vec![]);

        for invented in [
            "working closely with the authorities, including law enforcement",
            "including the law enforcement",
            "including law enforcement agencies",
            "relevant authorities including law enforcement",
        ] {
            let mut bad = s.clone();
            bad.quotes[0].text = invented.into();
            assert!(
                validate(&bad, &src, 60).iter().any(|v| matches!(v, Violation::QuoteNotVerbatim(..))),
                "accepted invented quote {invented:?}"
            );
        }
        assert_eq!(quote_core(" ...yes!? "), "yes");
        assert_eq!(quote_core("a, b"), "a, b");
        assert_eq!(quote_core("..."), "");
    }

    #[test]
    fn normalize_only_whitespace_and_quote_marks() {
        assert_eq!(normalize("  \u{201C}a\u{201D}\n b  \u{2019}c\u{2019} "), "\"a\" b 'c'");
        assert_ne!(normalize("Rebuild"), normalize("rebuild"));
    }

    #[test]
    fn parse_table() {
        let json = serde_json::to_string(&good()).expect("serializes");
        assert_eq!(parse(&format!("```json\n{json}\n```")), Ok(good()));
        assert!(parse("").is_err());
        assert!(parse("{\"headline\": 3}").is_err());
        assert!(parse("no json").is_err());
    }

    fn cand(id: i64, primary: bool, full: bool, usable: bool, text: &str) -> Candidate {
        Candidate {
            article_id: id,
            outlet: format!("o{id}"),
            labels: vec![],
            language: Some("en".into()),
            primary,
            full_text: full,
            usable,
            text: text.into(),
        }
    }

    #[test]
    fn select_sources_orders_trims_and_keeps_ids() {
        let cands = vec![
            cand(1, false, true, true, "short text"),
            cand(2, true, false, true, "primary statement"),
            cand(3, false, true, true, &"longer paragraph. ".repeat(40)),
            cand(4, false, true, false, "paywalled text"),
            cand(5, false, true, true, ""),
        ];
        let picked = select_sources(&cands, &[], 2, 50);
        assert_eq!(picked.iter().map(|d| d.article_id).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(picked.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["S1", "S2"]);
        assert!(picked[1].text.chars().count() <= 200);

        let kept = select_sources(&cands, &[("S3".into(), 3)], 3, 50);
        let ids: Vec<(String, i64)> = kept.iter().map(|d| (d.id.clone(), d.article_id)).collect();
        assert_eq!(ids, vec![("S4".into(), 2), ("S3".into(), 3), ("S5".into(), 1)]);
    }

    #[test]
    fn trim_keeps_whole_paragraphs() {
        assert_eq!(trim_to("one two\n\nthree four\n\nfive", 19), "one two\n\nthree four");
        assert_eq!(trim_to("one two\n\nthree four\n\nfive", 18), "one two");
        assert_eq!(trim_to("alpha beta gamma", 11), "alpha beta");
        assert_eq!(trim_to("", 10), "");
    }

    #[test]
    fn language_and_hash() {
        let mut ru = docs();
        ru.iter_mut().for_each(|d| d.language = Some("ru".into()));
        assert_eq!(output_language(&ru), "ru");
        assert_eq!(output_language(&docs()), "en");
        assert_eq!(output_language(&[]), "en");
        let mut swapped = docs();
        swapped.reverse();
        assert_eq!(source_hash(&docs()), source_hash(&swapped));
        assert_ne!(source_hash(&docs()), source_hash(&docs()[..1]));
    }

    #[test]
    fn prompts_carry_rules_sources_and_retry_reasons() {
        let sys = system_prompt(60);
        assert!(sys.contains("at most 60 words"));
        assert!(sys.contains("word for word"));
        let user = user_prompt(&docs(), "en", Some(&good()));
        assert!(user.contains("S1 — outlet S1:\nPolice said"));
        assert!(user.contains("Previous version"));
        assert!(user.contains("language \"en\""));
        let retry = retry_prompt(&user, &[Violation::UnknownPrimary("S7".into()).to_string()]);
        assert!(retry.contains("- primary_link S7 was not provided"));
    }

    #[test]
    fn new_segment_ids_table() {
        assert!(new_segment_ids(None, &good(), &[]).is_empty());
        let mut next = good();
        next.segments.push(fact("g3", "A third outlet confirmed the toll.", &["S3"]));
        assert_eq!(new_segment_ids(Some(&good()), &next, &["S3".into()]), vec!["g3".to_string()]);
        let mut edited = good();
        edited.segments[0] = fact("g1", "The mayor promised to rebuild.", &["S1"]);
        assert_eq!(new_segment_ids(Some(&good()), &edited, &[]), vec!["g1".to_string()]);
        assert!(new_segment_ids(Some(&good()), &good(), &[]).is_empty());
    }

    #[test]
    fn usable_and_updated_tables() {
        assert!(usable_text(false, "extracted", true));
        assert!(usable_text(false, "feed", true));
        assert!(usable_text(true, "feed", true));
        assert!(!usable_text(true, "extracted", true));
        assert!(!usable_text(true, "wayback", true));
        assert!(!usable_text(false, "feed", false));
        assert!(is_updated(Some(1), Some(2)));
        assert!(!is_updated(Some(2), Some(2)));
        assert!(!is_updated(None, Some(2)));
        assert!(!is_updated(Some(1), None));
    }

    #[test]
    fn plan_table() {
        let base = PlanInput {
            on_page: true,
            usable_sources: 2,
            total_sources: 2,
            age_hours: 1.0,
            paywall_wait_hours: 6.0,
            current_hash: "h2",
            latest_hash: Some("h1"),
        };
        assert_eq!(plan(&base), Plan::Synthesize);
        assert_eq!(plan(&PlanInput { latest_hash: Some("h2"), ..base }), Plan::Skip);
        assert_eq!(plan(&PlanInput { on_page: false, ..base }), Plan::Skip);
        assert_eq!(plan(&PlanInput { usable_sources: 1, ..base }), Plan::Skip);
        assert_eq!(plan(&PlanInput { usable_sources: 0, ..base }), Plan::Wait);
        assert_eq!(plan(&PlanInput { usable_sources: 0, age_hours: 7.0, ..base }), Plan::HeadlineOnly);
        assert_eq!(plan(&PlanInput { latest_hash: None, ..base }), Plan::Synthesize);
    }
}
