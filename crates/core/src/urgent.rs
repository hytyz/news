use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outlet {
    pub source_id: i64,
    pub major: bool,
    pub state_media: bool,
    pub state_aligned: bool,
    pub first_at: i64,
}

fn independent_majors(outlets: &[Outlet]) -> Vec<&Outlet> {
    let mut kept: Vec<&Outlet> = Vec::new();
    for o in outlets.iter().filter(|o| o.major && !o.state_media && !o.state_aligned) {
        match kept.iter().position(|k| k.source_id == o.source_id) {
            Some(i) if o.first_at < kept[i].first_at => kept[i] = o,
            Some(_) => {}
            None => kept.push(o),
        }
    }
    kept
}

pub fn major_count(outlets: &[Outlet]) -> usize {
    independent_majors(outlets).len()
}

pub fn majors_within(outlets: &[Outlet], window_secs: i64) -> usize {
    let mut times: Vec<i64> = independent_majors(outlets).iter().map(|o| o.first_at).collect();
    times.sort_unstable();
    let mut best = 0;
    let mut start = 0;
    for end in 0..times.len() {
        while times[end] - times[start] > window_secs {
            start += 1;
        }
        best = best.max(end - start + 1);
    }
    best
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub cluster_id: i64,
    pub importance: u8,
    pub followed: bool,
    pub available: bool,
    pub outlets: Vec<Outlet>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct LaneParams {
    pub min_importance: u8,
    pub min_majors: usize,
    pub per_day: usize,
}

pub fn qualifies(c: &Candidate, p: &LaneParams) -> bool {
    c.available && !c.followed && c.importance >= p.min_importance && major_count(&c.outlets) >= p.min_majors
}

pub fn allocate(candidates: &[Candidate], entered_last_day: &[i64], p: &LaneParams) -> Vec<i64> {
    let room = p.per_day.saturating_sub(entered_last_day.len());
    let mut eligible: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| qualifies(c, p) && !entered_last_day.contains(&c.cluster_id))
        .collect();
    eligible.sort_by(|a, b| {
        b.importance
            .cmp(&a.importance)
            .then(major_count(&b.outlets).cmp(&major_count(&a.outlets)))
            .then(a.cluster_id.cmp(&b.cluster_id))
    });
    eligible.into_iter().take(room).map(|c| c.cluster_id).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct AlertParams {
    pub importance: u8,
    pub min_majors: usize,
    pub window_secs: i64,
    pub cooldown_secs: i64,
}

pub fn alert_due(c: &Candidate, already_checked: bool, last_sent_at: Option<i64>, now: i64, p: &AlertParams) -> bool {
    let cooled = last_sent_at.is_none_or(|t| now - t >= p.cooldown_secs);
    !already_checked && cooled && c.importance >= p.importance && majors_within(&c.outlets, p.window_secs) >= p.min_majors
}

pub const CONFIRM_SYSTEM: &str = "You decide whether a news event justifies waking someone with a phone alert. \
Answer only with JSON {\"answer\": \"yes\"} or {\"answer\": \"no\"}. Say yes only if the reports describe a globally \
significant event on the scale of a war declaration, a nuclear incident or a head-of-state death. Anything smaller, \
speculative or regional is no.";

pub fn confirm_prompt(headline: &str, leads: &[String]) -> String {
    let reports: String = leads.iter().enumerate().map(|(i, l)| format!("Report {}: {}\n\n", i + 1, l.trim())).collect();
    format!("Is this a globally significant event on the scale of a war declaration, a nuclear incident or a head-of-state death?\n\nHeadline: {}\n\n{reports}", headline.trim())
}

#[derive(Deserialize)]
struct Confirmation {
    answer: String,
}

pub fn confirmed(reply: &str) -> bool {
    let trimmed = reply.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    serde_json::from_str::<Confirmation>(trimmed).is_ok_and(|c| c.answer.trim().eq_ignore_ascii_case("yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(source_id: i64, major: bool, state: bool, first_at: i64) -> Outlet {
        Outlet { source_id, major, state_media: state, state_aligned: false, first_at }
    }

    fn cand(id: i64, importance: u8, followed: bool, majors: usize) -> Candidate {
        Candidate {
            cluster_id: id,
            importance,
            followed,
            available: true,
            outlets: (0..majors as i64).map(|s| o(s, true, false, 1000 + s * 600)).collect(),
        }
    }

    const LANE: LaneParams = LaneParams { min_importance: 9, min_majors: 3, per_day: 2 };
    const ALERT: AlertParams = AlertParams { importance: 10, min_majors: 5, window_secs: 7200, cooldown_secs: 86_400 };

    #[test]
    fn major_counting_is_independent_and_distinct() {
        let outlets = vec![o(1, true, false, 10), o(1, true, false, 5), o(2, true, true, 1), o(3, false, false, 1), o(4, true, false, 20)];
        assert_eq!(major_count(&outlets), 2);
        let aligned = Outlet { state_aligned: true, ..o(5, true, false, 1) };
        assert_eq!(major_count(&[aligned]), 0);
        assert_eq!(major_count(&[]), 0);
    }

    #[test]
    fn majors_within_window_table() {
        let at = |times: &[i64]| times.iter().enumerate().map(|(i, t)| o(i as i64, true, false, *t)).collect::<Vec<_>>();
        let cases = [
            (vec![0, 3600, 7200, 7201], 3),
            (vec![0, 10_000, 20_000], 1),
            (vec![5, 5, 5, 5, 5], 5),
            (vec![], 0),
        ];
        for (times, expected) in cases {
            assert_eq!(majors_within(&at(&times), 7200), expected, "{times:?}");
        }
        let repeat = vec![o(1, true, false, 0), o(1, true, false, 100), o(2, true, false, 50)];
        assert_eq!(majors_within(&repeat, 7200), 2);
    }

    #[test]
    fn lane_qualification_table() {
        let cases = [
            (cand(1, 9, false, 3), true),
            (cand(1, 8, false, 5), false),
            (cand(1, 10, true, 5), false),
            (cand(1, 9, false, 2), false),
            (Candidate { available: false, ..cand(1, 10, false, 5) }, false),
        ];
        for (c, expected) in cases {
            assert_eq!(qualifies(&c, &LANE), expected, "{c:?}");
        }
    }

    #[test]
    fn allocate_respects_daily_limit_and_order() {
        let cands = vec![cand(1, 9, false, 3), cand(2, 10, false, 3), cand(3, 9, false, 6), cand(4, 9, true, 9)];
        assert_eq!(allocate(&cands, &[], &LANE), vec![2, 3]);
        assert_eq!(allocate(&cands, &[2], &LANE), vec![3]);
        assert!(allocate(&cands, &[7, 8], &LANE).is_empty());
        assert!(allocate(&[], &[], &LANE).is_empty());
    }

    #[test]
    fn alert_due_table() {
        let big = cand(1, 10, false, 5);
        let now = 100_000;
        let cases = [
            (big.clone(), false, None, true),
            (big.clone(), true, None, false),
            (big.clone(), false, Some(now - 3600), false),
            (big.clone(), false, Some(now - 86_400), true),
            (cand(1, 9, false, 9), false, None, false),
            (cand(1, 10, false, 4), false, None, false),
            (cand(1, 10, true, 5), false, None, true),
        ];
        for (c, checked, last, expected) in cases {
            assert_eq!(alert_due(&c, checked, last, now, &ALERT), expected, "{c:?} {checked} {last:?}");
        }
        let spread = Candidate {
            outlets: (0..5).map(|s| o(s, true, false, s * 3 * 3600)).collect(),
            ..cand(2, 10, false, 0)
        };
        assert!(!alert_due(&spread, false, None, now, &ALERT));
    }

    #[test]
    fn confirmation_is_strict() {
        let cases = [
            (r#"{"answer": "yes"}"#, true),
            (r#"{"answer": "YES "}"#, true),
            ("```json\n{\"answer\":\"yes\"}\n```", true),
            (r#"{"answer": "no"}"#, false),
            (r#"{"answer": "yes, probably"}"#, false),
            ("yes", false),
            ("", false),
        ];
        for (reply, expected) in cases {
            assert_eq!(confirmed(reply), expected, "{reply}");
        }
        let prompt = confirm_prompt(" War declared ", &["A".to_string(), "B".to_string()]);
        assert!(prompt.contains("Headline: War declared") && prompt.contains("Report 2: B"));
    }
}
