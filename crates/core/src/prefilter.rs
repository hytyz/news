use crate::embed::dot;

pub fn best_profile<'a>(vector: &[f32], profiles: impl IntoIterator<Item = (&'a str, &'a [f32])>) -> Option<(&'a str, f32)> {
    profiles
        .into_iter()
        .filter(|(_, p)| p.len() == vector.len())
        .map(|(slug, p)| (slug, dot(vector, p)))
        .filter(|(_, s)| s.is_finite())
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(a.0)))
}

pub fn passes(best_similarity: Option<f32>, floor: f32, always_classify: bool) -> bool {
    always_classify || best_similarity.is_some_and(|s| s >= floor)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorRow {
    pub floor: f32,
    pub relevant_kept: usize,
    pub relevant_total: usize,
    pub archived: usize,
    pub total: usize,
}

pub fn floor_table(points: &[(f32, bool)], floors: &[f32]) -> Vec<FloorRow> {
    floors
        .iter()
        .map(|&floor| FloorRow {
            floor,
            relevant_kept: points.iter().filter(|(s, r)| *r && *s >= floor).count(),
            relevant_total: points.iter().filter(|(_, r)| *r).count(),
            archived: points.iter().filter(|(s, _)| *s < floor).count(),
            total: points.len(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embed::normalize;

    fn unit(v: &[f32]) -> Vec<f32> {
        normalize(v).expect("non-zero")
    }

    #[test]
    fn best_profile_table() {
        let q = unit(&[1.0, 0.2]);
        let a = unit(&[1.0, 0.0]);
        let b = unit(&[0.0, 1.0]);
        let short = vec![1.0];
        let profiles: Vec<(&str, &[f32])> = vec![("b", &b), ("a", &a), ("short", &short)];
        assert_eq!(best_profile(&q, profiles).map(|p| p.0), Some("a"));
        assert_eq!(best_profile(&q, Vec::<(&str, &[f32])>::new()), None);
    }

    #[test]
    fn best_profile_tie_is_alphabetical() {
        let q = unit(&[1.0, 0.0]);
        let a = unit(&[1.0, 0.0]);
        let profiles: Vec<(&str, &[f32])> = vec![("zeta", &a), ("alpha", &a)];
        assert_eq!(best_profile(&q, profiles).map(|p| p.0), Some("alpha"));
    }

    #[test]
    fn floor_table_counts() {
        let points = [(0.30, false), (0.42, true), (0.50, true), (0.55, false), (0.61, true)];
        let rows = floor_table(&points, &[0.0, 0.45, 0.60, 0.70]);
        let summary: Vec<(usize, usize, usize)> = rows.iter().map(|r| (r.relevant_kept, r.archived, r.total)).collect();
        assert_eq!(summary, vec![(3, 0, 5), (2, 2, 5), (1, 4, 5), (0, 5, 5)]);
        assert!(rows.iter().all(|r| r.relevant_total == 3));
        assert!(floor_table(&[], &[0.5]).iter().all(|r| r.total == 0));
    }

    #[test]
    fn passes_table() {
        let cases = [
            (Some(0.60), 0.45, false, true),
            (Some(0.45), 0.45, false, true),
            (Some(0.44), 0.45, false, false),
            (None, 0.45, false, false),
            (Some(0.10), 0.45, true, true),
            (None, 0.45, true, true),
        ];
        for (sim, floor, always, expected) in cases {
            assert_eq!(passes(sim, floor, always), expected, "{sim:?} {floor} {always}");
        }
    }
}
