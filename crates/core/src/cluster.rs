use crate::embed::{dot, normalize};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    Join(i64),
    New,
    Ask(i64),
}

pub fn best_match<'a>(query: &[f32], candidates: impl IntoIterator<Item = (i64, &'a [f32])>) -> Option<(i64, f32)> {
    candidates
        .into_iter()
        .filter(|(_, c)| c.len() == query.len())
        .map(|(id, c)| (id, dot(query, c)))
        .filter(|(_, s)| s.is_finite())
        .max_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub join_at: f32,
    pub new_at: f32,
    pub same_source_ask_at: f32,
}

pub fn decide(best: Option<(i64, f32)>, t: Thresholds, same_source: bool) -> Decision {
    match best {
        Some((id, s)) if same_source => {
            if s >= t.same_source_ask_at {
                Decision::Ask(id)
            } else {
                Decision::New
            }
        }
        Some((id, s)) if s >= t.join_at => Decision::Join(id),
        Some((id, s)) if s > t.new_at => Decision::Ask(id),
        _ => Decision::New,
    }
}

pub fn may_recluster(own_cluster_size: i64) -> bool {
    own_cluster_size <= 1
}

pub fn within_ask_budget(decision: Decision, asked: usize, max_asks: usize) -> Decision {
    match decision {
        Decision::Ask(_) if asked >= max_asks => Decision::New,
        d => d,
    }
}

pub fn centroid_add(centroid: &[f32], members: i64, vector: &[f32]) -> Vec<f32> {
    if centroid.len() != vector.len() || members < 1 {
        return vector.to_vec();
    }
    let n = members as f32;
    let mean: Vec<f32> = centroid
        .iter()
        .zip(vector)
        .map(|(c, v)| (c * n + v) / (n + 1.0))
        .collect();
    normalize(&mean).unwrap_or_else(|| vector.to_vec())
}

const PROMPT_TEXT_CHARS: usize = 500;

pub const SAME_EVENT_SYSTEM: &str = "You compare two news reports. Reply with exactly one word: yes or no.";

fn clip(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(PROMPT_TEXT_CHARS).collect()
}

pub fn same_event_prompt(a: (&str, &str), b: (&str, &str)) -> String {
    format!(
        "Do these two news reports describe the same specific event (not just the same topic)? Answer with one word: yes or no.\n\nReport A: {}\n{}\n\nReport B: {}\n{}",
        a.0.trim(),
        clip(a.1),
        b.0.trim(),
        clip(b.1)
    )
}

pub fn parse_yes_no(reply: &str) -> bool {
    reply
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
        .starts_with("yes")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadState {
    pub read: bool,
    pub saved: bool,
}

pub fn merge_reading(target: ReadState, moved: ReadState) -> ReadState {
    ReadState { read: target.read, saved: target.saved || moved.saved }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeadCandidate {
    pub id: i64,
    pub primary: bool,
    pub full_text: bool,
    pub chars: usize,
}

pub fn lead_article(candidates: &[LeadCandidate]) -> Option<i64> {
    candidates
        .iter()
        .max_by_key(|c| (c.primary, c.full_text, c.chars, std::cmp::Reverse(c.id)))
        .map(|c| c.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        normalize(v).expect("non-zero")
    }

    #[test]
    fn may_recluster_table() {
        let cases = [(0, true), (1, true), (2, false), (40, false)];
        for (size, expected) in cases {
            assert_eq!(may_recluster(size), expected, "{size}");
        }
    }

    #[test]
    fn best_match_table() {
        let q = unit(&[1.0, 0.0]);
        let a = unit(&[1.0, 0.1]);
        let b = unit(&[0.0, 1.0]);
        let short = vec![1.0];
        let cands: Vec<(i64, &[f32])> = vec![(1, &a), (2, &b), (3, &short)];
        let (id, s) = best_match(&q, cands).expect("match");
        assert_eq!(id, 1);
        assert!(s > 0.99);
        assert_eq!(best_match(&q, Vec::<(i64, &[f32])>::new()), None);
        let short_only: Vec<(i64, &[f32])> = vec![(3, &short)];
        assert_eq!(best_match(&q, short_only), None);
    }

    #[test]
    fn best_match_tie_prefers_newer() {
        let q = unit(&[1.0, 0.0]);
        let a = unit(&[1.0, 0.0]);
        let cands: Vec<(i64, &[f32])> = vec![(5, &a), (9, &a), (7, &a)];
        assert_eq!(best_match(&q, cands).map(|m| m.0), Some(9));
    }

    const T: Thresholds = Thresholds { join_at: 0.85, new_at: 0.78, same_source_ask_at: 0.80 };

    #[test]
    fn decide_table() {
        let cases = [
            (None, Decision::New),
            (Some((4, 0.90)), Decision::Join(4)),
            (Some((4, 0.85)), Decision::Join(4)),
            (Some((4, 0.84)), Decision::Ask(4)),
            (Some((4, 0.79)), Decision::Ask(4)),
            (Some((4, 0.78)), Decision::New),
            (Some((4, 0.10)), Decision::New),
            (Some((4, -0.5)), Decision::New),
        ];
        for (best, expected) in cases {
            assert_eq!(decide(best, T, false), expected, "{best:?}");
        }
    }

    #[test]
    fn same_source_never_auto_joins() {
        let cases = [
            (Some((4, 0.99)), Decision::Ask(4)),
            (Some((4, 0.85)), Decision::Ask(4)),
            (Some((4, 0.80)), Decision::Ask(4)),
            (Some((4, 0.799)), Decision::New),
            (Some((4, 0.78)), Decision::New),
            (None, Decision::New),
        ];
        for (best, expected) in cases {
            assert_eq!(decide(best, T, true), expected, "{best:?}");
        }
    }

    #[test]
    fn ask_budget_table() {
        assert_eq!(within_ask_budget(Decision::Ask(3), 0, 30), Decision::Ask(3));
        assert_eq!(within_ask_budget(Decision::Ask(3), 29, 30), Decision::Ask(3));
        assert_eq!(within_ask_budget(Decision::Ask(3), 30, 30), Decision::New);
        assert_eq!(within_ask_budget(Decision::Join(3), 99, 30), Decision::Join(3));
        assert_eq!(within_ask_budget(Decision::New, 0, 0), Decision::New);
    }

    #[test]
    fn centroid_add_table() {
        let c = unit(&[1.0, 0.0]);
        let v = unit(&[0.0, 1.0]);
        let one = centroid_add(&c, 1, &v);
        assert!((one[0] - one[1]).abs() < 1e-6);
        assert!((dot(&one, &one) - 1.0).abs() < 1e-6);
        let heavy = centroid_add(&c, 9, &v);
        assert!(heavy[0] > heavy[1]);
        assert_eq!(centroid_add(&[], 3, &v), v);
        assert_eq!(centroid_add(&c, 0, &v), v);
        let opposite = unit(&[-1.0, 0.0]);
        assert_eq!(centroid_add(&c, 1, &opposite), opposite);
    }

    #[test]
    fn prompt_and_parse() {
        let p = same_event_prompt(("Rates rise", "The bank raised rates."), ("Bank hikes", &"x ".repeat(1000)));
        assert!(p.contains("Report A: Rates rise\nThe bank raised rates."));
        assert!(p.contains("Report B: Bank hikes"));
        assert!(p.len() < 1400);
        let cases = [
            ("yes", true),
            ("Yes.", true),
            (" **YES**", true),
            ("yes, both describe it", true),
            ("no", false),
            ("No.", false),
            ("", false),
            ("I think yes", false),
            ("maybe", false),
        ];
        for (reply, expected) in cases {
            assert_eq!(parse_yes_no(reply), expected, "{reply:?}");
        }
    }

    #[test]
    fn merge_reading_table() {
        let r = |read, saved| ReadState { read, saved };
        assert_eq!(merge_reading(r(false, false), r(true, true)), r(false, true));
        assert_eq!(merge_reading(r(true, false), r(false, false)), r(true, false));
        assert_eq!(merge_reading(r(false, true), r(false, false)), r(false, true));
        assert_eq!(merge_reading(r(false, false), r(false, false)), r(false, false));
    }

    #[test]
    fn lead_article_table() {
        let c = |id, primary, full_text, chars| LeadCandidate { id, primary, full_text, chars };
        assert_eq!(lead_article(&[]), None);
        assert_eq!(lead_article(&[c(1, false, true, 900), c(2, false, true, 2000)]), Some(2));
        assert_eq!(lead_article(&[c(1, false, true, 9000), c(2, true, false, 100)]), Some(2));
        assert_eq!(lead_article(&[c(1, false, false, 9000), c(2, false, true, 100)]), Some(2));
        assert_eq!(lead_article(&[c(3, false, true, 500), c(2, false, true, 500)]), Some(2));
    }
}
