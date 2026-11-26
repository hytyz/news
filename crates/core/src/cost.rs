use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
}

pub type Prices = BTreeMap<String, Price>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub day: String,
    pub stage: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

pub const STRONG_STAGES: [&str; 3] = ["synthesis", "translate", "alert"];

pub fn cost_of(u: &Usage, prices: &Prices) -> Option<f64> {
    prices
        .get(&u.model)
        .map(|p| (u.input_tokens as f64 * p.input + u.output_tokens as f64 * p.output) / 1_000_000.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayCost {
    pub day: String,
    pub total: f64,
    pub unpriced: Vec<String>,
}

pub fn by_day(usage: &[Usage], prices: &Prices) -> Vec<DayCost> {
    let mut days: BTreeMap<&str, (f64, Vec<String>)> = BTreeMap::new();
    for u in usage {
        let (total, unpriced) = days.entry(u.day.as_str()).or_default();
        match cost_of(u, prices) {
            Some(c) => *total += c,
            None if !unpriced.contains(&u.model) => unpriced.push(u.model.clone()),
            None => {}
        }
    }
    days.into_iter()
        .rev()
        .map(|(day, (total, unpriced))| DayCost { day: day.to_string(), total, unpriced })
        .collect()
}

pub fn month_total(days: &[DayCost], month: &str) -> f64 {
    days.iter().filter(|d| d.day.starts_with(month)).map(|d| d.total).sum()
}

pub fn projection(days: &[DayCost], today: &str, plan: f64) -> Option<f64> {
    let complete: Vec<f64> = days.iter().filter(|d| d.day.as_str() < today).take(7).map(|d| d.total).collect();
    if complete.is_empty() {
        return None;
    }
    Some(complete.iter().sum::<f64>() / complete.len() as f64 * 30.0 + plan)
}

pub fn month_spent(usage: &[Usage], prices: &Prices, month: &str, stages: Option<&[&str]>) -> f64 {
    usage
        .iter()
        .filter(|u| u.day.starts_with(month))
        .filter(|u| stages.is_none_or(|s| s.contains(&u.stage.as_str())))
        .filter_map(|u| cost_of(u, prices))
        .sum()
}

pub fn paused(spent: f64, budget: f64) -> bool {
    budget > 0.0 && spent >= budget
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(day: &str, stage: &str, model: &str, i: u64, o: u64) -> Usage {
        Usage { day: day.into(), stage: stage.into(), model: model.into(), input_tokens: i, output_tokens: o }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn prices() -> Prices {
        [
            ("flash".to_string(), Price { input: 1.0, output: 4.0 }),
            ("@cf/embed".to_string(), Price { input: 0.01, output: 0.0 }),
            ("@cf/classify".to_string(), Price { input: 0.2, output: 0.0 }),
        ]
        .into()
    }

    #[test]
    fn cost_and_days() {
        let usage = vec![
            u("2026-11-25", "synthesis", "flash", 1_000_000, 250_000),
            u("2026-11-25", "embed", "@cf/embed", 2_000_000, 0),
            u("2026-11-26", "classify", "mystery", 10, 10),
            u("2026-11-26", "translate", "flash", 500_000, 0),
        ];
        assert!(close(cost_of(&usage[0], &prices()).unwrap_or(0.0), 2.0));
        assert_eq!(cost_of(&usage[2], &prices()), None);
        let days = by_day(&usage, &prices());
        assert_eq!(days.iter().map(|d| d.day.as_str()).collect::<Vec<_>>(), vec!["2026-11-26", "2026-11-25"]);
        assert!(close(days[1].total, 2.02));
        assert!(close(days[0].total, 0.5));
        assert_eq!(days[0].unpriced, vec!["mystery"]);
        assert!(by_day(&[], &prices()).is_empty());
    }

    #[test]
    fn month_total_sums_billed_days() {
        let d = |day: &str, total| DayCost { day: day.into(), total, unpriced: vec![] };
        let days = vec![d("2026-11-02", 1.0), d("2026-11-01", 0.5), d("2026-10-31", 9.0)];
        assert!(close(month_total(&days, "2026-11"), 1.5));
        assert!(close(month_total(&[], "2026-11"), 0.0));
    }

    #[test]
    fn month_spent_and_guard() {
        let usage = vec![
            u("2026-10-31", "synthesis", "flash", 1_000_000, 0),
            u("2026-11-01", "synthesis", "flash", 1_000_000, 0),
            u("2026-11-02", "translate", "flash", 0, 1_000_000),
            u("2026-11-02", "embed", "@cf/embed", 1_000_000, 0),
            u("2026-11-03", "alert", "flash", 1_000_000, 0),
        ];
        assert!(close(month_spent(&usage, &prices(), "2026-11", Some(&STRONG_STAGES)), 6.0));
        assert!(close(month_spent(&usage, &prices(), "2026-11", None), 6.01));
        let cases = [(4.99, 5.0, false), (5.0, 5.0, true), (9.0, 5.0, true), (100.0, 0.0, false)];
        for (spent, budget, expected) in cases {
            assert_eq!(paused(spent, budget), expected, "{spent} {budget}");
        }
    }
}
