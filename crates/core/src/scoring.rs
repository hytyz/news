use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Weights {
    pub interest: f64,
    pub importance: f64,
    pub topic: f64,
    pub source: f64,
    pub author: f64,
    pub coverage: f64,
    pub primary: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct HalfLives {
    pub news: f64,
    pub analysis: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub interest_floor: f64,
    pub interest_ceiling: f64,
    pub half_lives: HalfLives,
    pub all_blocked_penalty: f64,
    pub updated_boost: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Inputs {
    pub liked_similarity: Option<f64>,
    pub disliked_similarity: Option<f64>,
    pub importance: u8,
    pub topic_weight: f64,
    pub source_weight: f64,
    pub author_weight: f64,
    pub independent_sources: usize,
    pub has_primary: bool,
    pub age_hours: f64,
    pub long_form: bool,
    pub all_blocked: bool,
    pub author_blocked: bool,
    pub updated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub name: &'static str,
    pub value: f64,
    pub weight: f64,
    pub contribution: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Penalty {
    pub name: &'static str,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Breakdown {
    pub parts: Vec<Part>,
    pub importance_raw: u8,
    pub importance: u8,
    pub base: f64,
    pub penalties: Vec<Penalty>,
    pub penalty: f64,
    pub half_life_hours: f64,
    pub age_hours: f64,
    pub recency: f64,
    pub boost: f64,
    pub total: f64,
    pub excluded: Option<&'static str>,
}

const LONG_FORM: [&str; 3] = ["analysis", "feature", "opinion"];

pub fn is_long_form(content_types: &[String]) -> bool {
    !content_types.is_empty() && content_types.iter().all(|t| LONG_FORM.contains(&t.as_str()))
}

pub fn sigmoid(w: f64) -> f64 {
    1.0 / (1.0 + (-w).exp())
}

pub fn interest(liked: Option<f64>, disliked: Option<f64>, floor: f64, ceiling: f64) -> f64 {
    let raw = liked.unwrap_or(floor) - 0.5 * disliked.unwrap_or(0.0);
    let span = (ceiling - floor).max(1e-9);
    ((raw - floor) / span).clamp(0.0, 1.0)
}

pub fn coverage(independent_sources: usize) -> f64 {
    ((1.0 + independent_sources as f64).ln() / 11f64.ln()).min(1.0)
}

pub fn recency(age_hours: f64, half_life_hours: f64) -> f64 {
    0.5_f64.powf(age_hours.max(0.0) / half_life_hours.max(1e-9))
}

pub fn penalties(i: &Inputs, p: &Params) -> Vec<Penalty> {
    i.all_blocked
        .then_some(Penalty { name: "all sources blocked or paywalled", value: p.all_blocked_penalty })
        .into_iter()
        .collect()
}

pub fn score(i: &Inputs, w: &Weights, p: &Params) -> Breakdown {
    let part = |name, value: f64, weight: f64| Part { name, value, weight, contribution: value * weight };
    let importance = i.importance.min(10);
    let parts = vec![
        part("interest", interest(i.liked_similarity, i.disliked_similarity, p.interest_floor, p.interest_ceiling), w.interest),
        part("importance", f64::from(importance) / 10.0, w.importance),
        part("topic", sigmoid(i.topic_weight), w.topic),
        part("source", sigmoid(i.source_weight), w.source),
        part("author", sigmoid(i.author_weight), w.author),
        part("coverage", coverage(i.independent_sources), w.coverage),
        part("primary", if i.has_primary { 1.0 } else { 0.0 }, w.primary),
    ];
    let base: f64 = parts.iter().map(|p| p.contribution).sum();
    let penalties = penalties(i, p);
    let penalty: f64 = penalties.iter().map(|x| x.value).sum();
    let half_life_hours = if i.long_form { p.half_lives.analysis } else { p.half_lives.news };
    let recency = recency(i.age_hours, half_life_hours);
    let boost = if i.updated { p.updated_boost } else { 0.0 };
    let excluded = i.author_blocked.then_some("blocked author");
    let total = if excluded.is_some() { 0.0 } else { (base - penalty).max(0.0) * recency + boost };
    Breakdown {
        parts,
        importance_raw: i.importance.min(10),
        importance,
        base,
        penalties,
        penalty,
        half_life_hours, age_hours: i.age_hours, recency, boost, total, excluded }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Weights = Weights {
        interest: 0.35,
        importance: 0.20,
        topic: 0.15,
        source: 0.10,
        author: 0.05,
        coverage: 0.10,
        primary: 0.05,
    };
    const P: Params = Params {
        interest_floor: 0.40,
        interest_ceiling: 0.70,
        half_lives: HalfLives { news: 18.0, analysis: 168.0 },
        all_blocked_penalty: 0.3,
        updated_boost: 0.1,
    };

    fn inputs() -> Inputs {
        Inputs {
            liked_similarity: Some(0.55),
            disliked_similarity: None,
            importance: 7,
            topic_weight: 0.0,
            source_weight: 0.0,
            author_weight: 0.0,
            independent_sources: 1,
            has_primary: false,
            age_hours: 0.0,
            long_form: false,
            all_blocked: false,
            author_blocked: false,
            updated: false,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn breakdown_is_complete_and_adds_up() {
        let b = score(&inputs(), &W, &P);
        assert_eq!(
            b.parts.iter().map(|p| p.name).collect::<Vec<_>>(),
            ["interest", "importance", "topic", "source", "author", "coverage", "primary"]
        );
        let sum: f64 = b.parts.iter().map(|p| p.value * p.weight).sum();
        assert!(close(b.base, sum));
        assert!(close(b.total, b.base));
        assert!(close(b.parts[0].value, 0.5));
        assert!(close(b.parts[2].value, 0.5));
        assert!(close(b.parts[5].value, 2f64.ln() / 11f64.ln()));
    }

    #[test]
    fn recency_halves_at_half_life() {
        let news = score(&Inputs { age_hours: 18.0, ..inputs() }, &W, &P);
        assert!(close(news.recency, 0.5));
        assert!(close(news.total, news.base * 0.5));
        let analysis = score(&Inputs { age_hours: 18.0, long_form: true, ..inputs() }, &W, &P);
        assert!(analysis.recency > 0.9);
        assert!(close(analysis.half_life_hours, 168.0));
    }

    #[test]
    fn penalties_boost_and_exclusion() {
        let blocked = score(&Inputs { all_blocked: true, ..inputs() }, &W, &P);
        assert!(close(blocked.penalty, 0.3));
        assert!(close(blocked.total, (blocked.base - 0.3).max(0.0)));
        let updated = score(&Inputs { updated: true, ..inputs() }, &W, &P);
        assert!(close(updated.total, updated.base + 0.1));
        let excluded = score(&Inputs { author_blocked: true, ..inputs() }, &W, &P);
        assert_eq!(excluded.excluded, Some("blocked author"));
        assert_eq!(excluded.total, 0.0);
    }

    #[test]
    fn interest_table() {
        let cases = [
            (Some(0.40), None, 0.0),
            (Some(0.70), None, 1.0),
            (Some(0.55), None, 0.5),
            (Some(0.90), None, 1.0),
            (Some(0.30), None, 0.0),
            (Some(0.70), Some(0.20), 2.0 / 3.0),
            (None, None, 0.0),
        ];
        for (liked, disliked, expected) in cases {
            assert!(close(interest(liked, disliked, 0.40, 0.70), expected), "{liked:?} {disliked:?}");
        }
        assert!(interest(Some(0.5), None, 0.5, 0.5).is_finite());
    }

    #[test]
    fn coverage_and_sigmoid() {
        assert_eq!(coverage(0), 0.0);
        assert!(close(coverage(10), 1.0));
        assert!(close(coverage(50), 1.0));
        assert!(close(sigmoid(0.0), 0.5));
        assert!(sigmoid(3.0) > 0.9 && sigmoid(-3.0) < 0.1);
    }

    #[test]
    fn long_form_table() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(!is_long_form(&s(&[])));
        assert!(is_long_form(&s(&["analysis"])));
        assert!(is_long_form(&s(&["feature", "opinion"])));
        assert!(!is_long_form(&s(&["analysis", "report"])));
    }
}
