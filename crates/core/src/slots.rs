use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub cluster_id: i64,
    pub category: Option<String>,
    pub importance: u8,
    pub gate: u8,
    pub score: f64,
    pub available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub slot_no: usize,
    pub cluster_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub slots: usize,
    pub per_category: usize,
    pub third_slot_importance: u8,
    pub global_floor: f64,
    pub replace_margin: f64,
}

pub const PER_CATEGORY: usize = 2;

const HARD_CAP: usize = 3;

pub fn eligible(c: &Candidate, p: &Params) -> bool {
    c.available && c.category.is_some() && c.importance >= c.gate && c.score >= p.global_floor
}

fn can_take(count: usize, importance: u8, p: &Params) -> bool {
    count < p.per_category || (count < HARD_CAP.max(p.per_category) && count == p.per_category && importance >= p.third_slot_importance)
}

fn rank(a: &&Candidate, b: &&Candidate) -> Ordering {
    b.score
        .total_cmp(&a.score)
        .then(b.importance.cmp(&a.importance))
        .then(b.cluster_id.cmp(&a.cluster_id))
}

fn count_in(placed: &[(usize, &Candidate)], category: &Option<String>) -> usize {
    placed.iter().filter(|(_, c)| &c.category == category).count()
}

pub fn allocate(candidates: &[Candidate], current: &[Placed], p: &Params) -> Vec<Placed> {
    let pool: Vec<&Candidate> = candidates.iter().filter(|c| eligible(c, p)).collect();
    let find = |id: i64| pool.iter().copied().find(|c| c.cluster_id == id);

    let mut placed: Vec<(usize, &Candidate)> = Vec::new();
    for slot in current.iter().filter(|s| s.slot_no < p.slots) {
        if let Some(c) = find(slot.cluster_id) {
            if placed.iter().all(|(n, pc)| *n != slot.slot_no && pc.cluster_id != c.cluster_id)
                && can_take(count_in(&placed, &c.category), c.importance, p)
            {
                placed.push((slot.slot_no, c));
            }
        }
    }

    let mut waiting: Vec<&Candidate> = pool
        .iter()
        .copied()
        .filter(|c| placed.iter().all(|(_, pc)| pc.cluster_id != c.cluster_id))
        .collect();
    waiting.sort_by(rank);

    for c in waiting {
        let free = (0..p.slots).find(|n| placed.iter().all(|(s, _)| s != n));
        if let Some(slot_no) = free {
            if can_take(count_in(&placed, &c.category), c.importance, p) {
                placed.push((slot_no, c));
            }
            continue;
        }
        let victim = placed
            .iter()
            .enumerate()
            .filter(|(_, (_, inc))| c.score > inc.score + p.replace_margin)
            .filter(|(_, (_, inc))| {
                let count = count_in(&placed, &c.category) - usize::from(inc.category == c.category);
                can_take(count, c.importance, p)
            })
            .min_by(|(_, (_, a)), (_, (_, b))| a.score.total_cmp(&b.score).then(a.cluster_id.cmp(&b.cluster_id)))
            .map(|(i, (slot_no, _))| (i, *slot_no));
        if let Some((i, slot_no)) = victim {
            placed[i] = (slot_no, c);
        }
    }

    let mut out: Vec<Placed> = placed
        .into_iter()
        .map(|(slot_no, c)| Placed { slot_no, cluster_id: c.cluster_id })
        .collect();
    out.sort_by_key(|s| s.slot_no);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Params = Params { slots: 10, per_category: 2, third_slot_importance: 9, global_floor: 0.25, replace_margin: 0.15 };

    fn c(id: i64, cat: &str, importance: u8, score: f64) -> Candidate {
        Candidate { cluster_id: id, category: Some(cat.into()), importance, gate: 5, score, available: true }
    }

    fn ids(placed: &[Placed]) -> Vec<i64> {
        let mut v: Vec<i64> = placed.iter().map(|s| s.cluster_id).collect();
        v.sort();
        v
    }

    #[test]
    fn empty_input() {
        assert!(allocate(&[], &[], &P).is_empty());
    }

    #[test]
    fn fills_by_score_with_no_minimums() {
        let cands = vec![c(1, "a", 6, 0.5), c(2, "b", 6, 0.9), c(3, "c", 6, 0.7)];
        let got = allocate(&cands, &[], &P);
        assert_eq!(got, vec![
            Placed { slot_no: 0, cluster_id: 2 },
            Placed { slot_no: 1, cluster_id: 3 },
            Placed { slot_no: 2, cluster_id: 1 },
        ]);
    }

    #[test]
    fn category_cap_third_only_if_important_never_fourth() {
        let cands = vec![
            c(1, "a", 6, 0.90),
            c(2, "a", 6, 0.85),
            c(3, "a", 8, 0.80),
            c(4, "a", 9, 0.75),
            c(5, "a", 10, 0.70),
            c(6, "b", 6, 0.30),
        ];
        assert_eq!(ids(&allocate(&cands, &[], &P)), vec![1, 2, 4, 6]);
    }

    #[test]
    fn all_categories_capped_leaves_empty_slots() {
        let cands: Vec<Candidate> = (0..12).map(|i| c(i, if i % 2 == 0 { "a" } else { "b" }, 6, 0.9 - i as f64 * 0.01)).collect();
        assert_eq!(allocate(&cands, &[], &P).len(), 4);
    }

    #[test]
    fn gate_floor_availability_and_uncategorised() {
        let mut low_gate = c(1, "a", 6, 0.9);
        low_gate.gate = 7;
        let below_floor = c(2, "b", 6, 0.2);
        let mut read = c(3, "c", 6, 0.9);
        read.available = false;
        let mut none = c(4, "d", 6, 0.9);
        none.category = None;
        let ok = c(5, "e", 7, 0.5);
        assert_eq!(ids(&allocate(&[low_gate, below_floor, read, none, ok], &[], &P)), vec![5]);
    }

    #[test]
    fn incumbents_keep_slots() {
        let cands = vec![c(1, "a", 6, 0.40), c(2, "b", 6, 0.50), c(3, "c", 6, 0.52)];
        let current: Vec<Placed> = vec![Placed { slot_no: 4, cluster_id: 1 }];
        let full: Vec<Candidate> = (10..19).map(|i| c(i, &format!("x{i}"), 6, 0.45)).chain(cands).collect();
        let current: Vec<Placed> = current
            .into_iter()
            .chain((0..10).filter(|n| *n != 4).zip(10..19).map(|(slot_no, id)| Placed { slot_no, cluster_id: id }))
            .collect();
        let got = allocate(&full, &current, &P);
        assert!(got.contains(&Placed { slot_no: 4, cluster_id: 1 }));
        assert!(!got.iter().any(|s| s.cluster_id == 2 || s.cluster_id == 3));
    }

    #[test]
    fn strong_candidate_replaces_weakest_incumbent() {
        let mut cands: Vec<Candidate> = (0..10).map(|i| c(i, &format!("x{i}"), 6, 0.5 + i as f64 * 0.01)).collect();
        cands.push(c(99, "new", 8, 0.70));
        let current: Vec<Placed> = (0..10).map(|i| Placed { slot_no: i as usize, cluster_id: i }).collect();
        let got = allocate(&cands, &current, &P);
        assert!(got.contains(&Placed { slot_no: 0, cluster_id: 99 }));
        assert!(!got.iter().any(|s| s.cluster_id == 0));
        assert_eq!(got.len(), 10);
    }

    #[test]
    fn replacement_respects_caps() {
        let mut cands: Vec<Candidate> = (0..8).map(|i| c(i, &format!("x{i}"), 6, 0.5)).collect();
        cands.push(c(8, "a", 6, 0.6));
        cands.push(c(9, "a", 6, 0.6));
        cands.push(c(99, "a", 6, 0.95));
        let current: Vec<Placed> = (0..10).map(|i| Placed { slot_no: i as usize, cluster_id: i }).collect();
        let got = allocate(&cands, &current, &P);
        assert!(got.contains(&Placed { slot_no: 8, cluster_id: 99 }));
        assert_eq!(ids(&got), vec![0, 1, 2, 3, 4, 5, 6, 7, 9, 99]);

        cands.retain(|x| x.cluster_id != 99);
        cands.push(c(99, "a", 6, 0.70));
        let close = allocate(&cands, &current, &P);
        assert!(!close.iter().any(|s| s.cluster_id == 99));
    }

    #[test]
    fn read_story_frees_its_slot_for_the_best_waiting() {
        let mut cands = vec![c(1, "a", 6, 0.9), c(2, "b", 6, 0.8), c(3, "c", 6, 0.6)];
        cands[0].available = false;
        let current = vec![Placed { slot_no: 0, cluster_id: 1 }, Placed { slot_no: 1, cluster_id: 2 }];
        let got = allocate(&cands, &current, &P);
        assert_eq!(got, vec![Placed { slot_no: 0, cluster_id: 3 }, Placed { slot_no: 1, cluster_id: 2 }]);
    }

    #[test]
    fn ties_are_deterministic() {
        let cands = vec![c(1, "a", 6, 0.5), c(2, "b", 6, 0.5), c(3, "c", 7, 0.5)];
        let p = Params { slots: 2, ..P };
        assert_eq!(ids(&allocate(&cands, &[], &p)), vec![2, 3]);
    }
}
