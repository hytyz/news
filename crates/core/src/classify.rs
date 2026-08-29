use serde_json::Value;

pub const CONTENT_TYPES: [&str; 8] = [
    "report",
    "analysis",
    "opinion",
    "primary",
    "press_release",
    "preprint",
    "feature",
    "datamined",
];

pub const NO_CATEGORY: &str = "none";

const ARTICLE_CHARS: usize = 800;
const SUBTOPIC_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub category: Option<String>,
    pub subtopic: String,
    pub importance: u8,
    pub content_type: String,
    pub is_breaking: bool,
}

pub fn system_prompt(categories: &[(&str, &str)]) -> String {
    let list: String = categories
        .iter()
        .map(|(slug, description)| format!("- {slug}: {description}\n"))
        .collect();
    format!(
        "You label news articles. Reply with JSON only, no prose: {{\"items\": [{{\"n\": <article number>, \"category\": <slug>, \"subtopic\": <2-5 words>, \"importance\": <1-10>, \"content_type\": <type>, \"is_breaking\": <true|false>}}]}} with one item per article.\n\n\
Categories (use the slug; use \"{NO_CATEGORY}\" if none fits):\n{list}\n\
Importance is world-level, not personal: 10 = war declared on a major power, nuclear incident, head-of-state death; 8-9 = major national or international development; 6-7 = clearly notable within its field; 4-5 = routine news; 1-3 = trivia, promotions, minor updates.\n\n\
Off-topic, always category \"{NO_CATEGORY}\" with importance 1-2: sponsored posts, crowdfunding campaigns, deals and discounts, job ads, career advice, webinars, tutorials, how-to guides and textbook-style explainers.\n\n\
Routine security notices (vendor advisories, vulnerability catalog additions, patch round-ups) are importance 3-4 unless the flaw is being actively exploited at scale or affects widely used consumer or infrastructure systems.\n\n\
content_type is one of: report (straight news), analysis (explains or interprets), opinion (argues a view), primary (official statement, filing, advisory, release notes from the source itself), press_release (promotional company announcement), preprint (unreviewed research paper), feature (long-form story, profile, review), datamined (leaked or datamined content not officially announced)."
    )
}

fn clip(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(ARTICLE_CHARS).collect()
}

pub fn user_prompt(articles: &[(&str, &str)]) -> String {
    articles
        .iter()
        .enumerate()
        .map(|(i, (title, text))| format!("Article {}:\nTitle: {}\nText: {}\n", i + 1, title.trim(), clip(text)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn json_object(reply: &str) -> Option<Value> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    (end > start).then(|| serde_json::from_str(&reply[start..=end]).ok()).flatten()
}

fn normalize_type(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    CONTENT_TYPES.contains(&t.as_str()).then_some(t)
}

fn label_of(item: &Value, categories: &[&str]) -> Option<Label> {
    let category = item.get("category")?.as_str()?.trim().to_ascii_lowercase();
    let category = if category == NO_CATEGORY {
        None
    } else if categories.contains(&category.as_str()) {
        Some(category)
    } else {
        return None;
    };
    let importance = item.get("importance")?.as_f64()?;
    if !(1.0..=10.0).contains(&importance) || importance.fract() != 0.0 {
        return None;
    }
    let subtopic: String = item
        .get("subtopic")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .chars()
        .take(SUBTOPIC_CHARS)
        .collect();
    Some(Label {
        category,
        subtopic,
        importance: importance as u8,
        content_type: normalize_type(item.get("content_type")?.as_str()?)?,
        is_breaking: item.get("is_breaking").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn parse(reply: &str, n: usize, categories: &[&str]) -> Vec<Option<Label>> {
    let items: Vec<Value> = json_object(reply)
        .and_then(|v| v.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    (1..=n)
        .map(|k| {
            items
                .iter()
                .find(|it| it.get("n").and_then(Value::as_u64) == Some(k as u64))
                .or_else(|| (items.len() == n).then(|| &items[k - 1]))
                .and_then(|it| label_of(it, categories))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleLabel {
    pub category: Option<String>,
    pub subtopic: String,
    pub importance: u8,
    pub content_type: String,
    pub is_lead: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterLabel {
    pub category: Option<String>,
    pub subtopic: String,
    pub importance: u8,
    pub content_types: Vec<String>,
}

pub fn summarize(labels: &[ArticleLabel]) -> Option<ClusterLabel> {
    let lead = labels.iter().find(|l| l.is_lead).or_else(|| labels.first())?;
    let mut tally: Vec<(Option<&String>, usize)> = Vec::new();
    for l in labels {
        match tally.iter_mut().find(|(c, _)| *c == l.category.as_ref()) {
            Some(entry) => entry.1 += 1,
            None => tally.push((l.category.as_ref(), 1)),
        }
    }
    let top = tally.iter().map(|(_, n)| *n).max().unwrap_or(0);
    let winners: Vec<Option<&String>> = tally.iter().filter(|(_, n)| *n == top).map(|(c, _)| *c).collect();
    let category = if winners.contains(&lead.category.as_ref()) {
        lead.category.clone()
    } else {
        winners.first().copied().flatten().cloned()
    };
    let subtopic = labels
        .iter()
        .filter(|l| l.category == category && !l.subtopic.is_empty())
        .max_by_key(|l| (l.importance, l.is_lead))
        .map(|l| l.subtopic.clone())
        .unwrap_or_default();
    let mut content_types: Vec<String> = labels.iter().map(|l| l.content_type.clone()).collect();
    content_types.sort();
    content_types.dedup();
    Some(ClusterLabel {
        category,
        subtopic,
        importance: labels.iter().map(|l| l.importance).max().unwrap_or(1),
        content_types,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Truth {
    pub category: Option<String>,
    pub importance: u8,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EvalReport {
    pub total: usize,
    pub invalid: usize,
    pub category_correct: usize,
    pub content_type_correct: usize,
    pub importance_mean_abs_error: f64,
    pub importance_within_one: usize,
}

pub fn evaluate(pairs: &[(Truth, Option<Label>)]) -> EvalReport {
    let valid: Vec<(&Truth, &Label)> = pairs.iter().filter_map(|(t, l)| l.as_ref().map(|l| (t, l))).collect();
    let errors: Vec<u8> = valid.iter().map(|(t, l)| t.importance.abs_diff(l.importance)).collect();
    EvalReport {
        total: pairs.len(),
        invalid: pairs.len() - valid.len(),
        category_correct: valid.iter().filter(|(t, l)| t.category == l.category).count(),
        content_type_correct: valid.iter().filter(|(t, l)| t.content_type == l.content_type).count(),
        importance_mean_abs_error: if errors.is_empty() {
            0.0
        } else {
            errors.iter().map(|e| f64::from(*e)).sum::<f64>() / errors.len() as f64
        },
        importance_within_one: errors.iter().filter(|e| **e <= 1).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATS: [&str; 3] = ["cybersecurity", "games", "math"];

    #[test]
    fn prompts_contain_inputs() {
        let sys = system_prompt(&[("games", "Path of Exile"), ("math", "Major results")]);
        assert!(sys.contains("- games: Path of Exile\n"));
        assert!(sys.contains("\"none\""));
        assert!(sys.contains("datamined"));
        assert!(sys.contains("sponsored posts, crowdfunding campaigns"));
        assert!(sys.contains("Routine security notices"));
        let user = user_prompt(&[("Title A", "body  text"), ("Title B", &"x".repeat(2000))]);
        assert!(user.contains("Article 1:\nTitle: Title A\nText: body text\n"));
        assert!(user.contains("Article 2:"));
        assert!(user.len() < 1000);
    }

    #[test]
    fn parse_valid_batch() {
        let reply = r#"Sure! {"items": [
            {"n": 2, "category": "Games", "subtopic": " Path of Exile  2 league ", "importance": 6, "content_type": "datamined", "is_breaking": false},
            {"n": 1, "category": "cybersecurity", "subtopic": "fifa breach", "importance": 7, "content_type": "Press Release", "is_breaking": true}
        ]} hope that helps"#;
        let got = parse(reply, 2, &CATS);
        assert_eq!(
            got[0],
            Some(Label {
                category: Some("cybersecurity".into()),
                subtopic: "fifa breach".into(),
                importance: 7,
                content_type: "press_release".into(),
                is_breaking: true
            })
        );
        assert_eq!(got[1].as_ref().map(|l| l.subtopic.as_str()), Some("path of exile 2 league"));
        assert_eq!(got[1].as_ref().and_then(|l| l.category.as_deref()), Some("games"));
    }

    #[test]
    fn parse_rejects_bad_items_individually() {
        let reply = r#"{"items": [
            {"n": 1, "category": "none", "subtopic": "", "importance": 3, "content_type": "report"},
            {"n": 2, "category": "astrology", "subtopic": "x", "importance": 5, "content_type": "report"},
            {"n": 3, "category": "math", "subtopic": "x", "importance": 11, "content_type": "report"},
            {"n": 4, "category": "math", "subtopic": "x", "importance": 6.5, "content_type": "report"},
            {"n": 5, "category": "math", "subtopic": "x", "importance": 6, "content_type": "rumour"},
            {"n": 6, "category": "math", "importance": 6, "content_type": "analysis"}
        ]}"#;
        let got = parse(reply, 6, &CATS);
        assert_eq!(got[0].as_ref().map(|l| l.category.clone()), Some(None));
        assert_eq!(got[1], None);
        assert_eq!(got[2], None);
        assert_eq!(got[3], None);
        assert_eq!(got[4], None);
        assert_eq!(got[5].as_ref().map(|l| (l.subtopic.as_str(), l.is_breaking)), Some(("", false)));
    }

    #[test]
    fn parse_without_numbers_uses_order_only_when_counts_match() {
        let item = r#"{"category": "math", "subtopic": "x", "importance": 5, "content_type": "report"}"#;
        let two = format!(r#"{{"items": [{item}, {item}]}}"#);
        assert!(parse(&two, 2, &CATS).iter().all(Option::is_some));
        assert!(parse(&two, 3, &CATS).iter().all(Option::is_none));
    }

    #[test]
    fn parse_garbage() {
        assert_eq!(parse("", 2, &CATS), vec![None, None]);
        assert_eq!(parse("no json here", 1, &CATS), vec![None]);
        assert_eq!(parse("{\"items\": 5}", 1, &CATS), vec![None]);
        assert_eq!(parse("{broken", 1, &CATS), vec![None]);
        assert!(parse("{}", 0, &CATS).is_empty());
    }

    #[test]
    fn evaluate_table() {
        let t = |c: Option<&str>, i, ct: &str| Truth { category: c.map(String::from), importance: i, content_type: ct.into() };
        let l = |c: Option<&str>, i, ct: &str| Label {
            category: c.map(String::from),
            subtopic: String::new(),
            importance: i,
            content_type: ct.into(),
            is_breaking: false,
        };
        let pairs = vec![
            (t(Some("math"), 7, "report"), Some(l(Some("math"), 7, "report"))),
            (t(Some("math"), 7, "report"), Some(l(Some("games"), 4, "analysis"))),
            (t(None, 3, "feature"), Some(l(None, 4, "feature"))),
            (t(Some("f1"), 5, "report"), None),
        ];
        let r = evaluate(&pairs);
        assert_eq!((r.total, r.invalid, r.category_correct, r.content_type_correct, r.importance_within_one), (4, 1, 2, 2, 2));
        assert!((r.importance_mean_abs_error - 4.0 / 3.0).abs() < 1e-9);
        assert_eq!(evaluate(&[]).importance_mean_abs_error, 0.0);
    }

    fn al(category: Option<&str>, importance: u8, content_type: &str, is_lead: bool) -> ArticleLabel {
        ArticleLabel {
            category: category.map(String::from),
            subtopic: format!("{}-{importance}", category.unwrap_or("none")),
            importance,
            content_type: content_type.into(),
            is_lead,
        }
    }

    #[test]
    fn summarize_table() {
        assert_eq!(summarize(&[]), None);
        let one = summarize(&[al(Some("math"), 6, "report", true)]).expect("one");
        assert_eq!((one.category.as_deref(), one.importance), (Some("math"), 6));

        let majority = summarize(&[
            al(Some("games"), 5, "report", true),
            al(Some("cybersecurity"), 8, "analysis", false),
            al(Some("cybersecurity"), 6, "report", false),
        ])
        .expect("majority");
        assert_eq!(majority.category.as_deref(), Some("cybersecurity"));
        assert_eq!(majority.importance, 8);
        assert_eq!(majority.subtopic, "cybersecurity-8");
        assert_eq!(majority.content_types, vec!["analysis".to_string(), "report".to_string()]);

        let tie = summarize(&[al(Some("games"), 5, "report", false), al(Some("math"), 7, "report", true)])
            .expect("tie");
        assert_eq!(tie.category.as_deref(), Some("math"));

        let none = summarize(&[al(None, 3, "report", true), al(None, 2, "report", false), al(Some("math"), 9, "report", false)])
            .expect("none");
        assert_eq!(none.category, None);
        assert_eq!(none.importance, 9);
    }
}
