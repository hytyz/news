use std::collections::BTreeMap;

use crate::embed::normalize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reason {
    MoreLikeThis,
    GreatWriter,
    TrustedSource,
    Important,
    DontCare,
    Boring,
    WrongTopic,
    PoorQuality,
    AlreadyKnew,
    TooLong,
    QuickExit,
    LongRead,
}

pub const STORY_REASONS: [Reason; 7] = [
    Reason::MoreLikeThis,
    Reason::Important,
    Reason::DontCare,
    Reason::Boring,
    Reason::WrongTopic,
    Reason::TooLong,
    Reason::AlreadyKnew,
];

pub const SOURCE_REASONS: [Reason; 3] = [Reason::TrustedSource, Reason::PoorQuality, Reason::GreatWriter];

pub const DISMISS_REASONS: [Reason; 5] =
    [Reason::DontCare, Reason::Boring, Reason::WrongTopic, Reason::PoorQuality, Reason::AlreadyKnew];

impl Reason {
    pub fn slug(self) -> &'static str {
        match self {
            Reason::MoreLikeThis => "more_like_this",
            Reason::GreatWriter => "great_writer",
            Reason::TrustedSource => "trusted_source",
            Reason::Important => "important",
            Reason::DontCare => "dont_care",
            Reason::Boring => "boring",
            Reason::WrongTopic => "wrong_topic",
            Reason::PoorQuality => "poor_quality",
            Reason::AlreadyKnew => "already_knew",
            Reason::TooLong => "too_long",
            Reason::QuickExit => "quick_exit",
            Reason::LongRead => "long_read",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reason::MoreLikeThis => "more like this",
            Reason::GreatWriter => "great writer",
            Reason::TrustedSource => "trusted source",
            Reason::Important => "important",
            Reason::DontCare => "don't care",
            Reason::Boring => "boring",
            Reason::WrongTopic => "wrong topic",
            Reason::PoorQuality => "poor quality",
            Reason::AlreadyKnew => "already knew",
            Reason::TooLong => "too long",
            Reason::QuickExit => "left quickly",
            Reason::LongRead => "read in full",
        }
    }

    pub fn parse(s: &str) -> Option<Reason> {
        [
            Reason::MoreLikeThis,
            Reason::GreatWriter,
            Reason::TrustedSource,
            Reason::Important,
            Reason::DontCare,
            Reason::Boring,
            Reason::WrongTopic,
            Reason::PoorQuality,
            Reason::AlreadyKnew,
            Reason::TooLong,
            Reason::QuickExit,
            Reason::LongRead,
        ]
        .into_iter()
        .find(|r| r.slug() == s)
    }

    pub fn dismisses(self) -> bool {
        DISMISS_REASONS.contains(&self)
    }

    pub fn is_implicit(self) -> bool {
        matches!(self, Reason::QuickExit | Reason::LongRead)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Entity {
    Topic(String),
    Category(String),
    Source(i64),
    Author(i64),
    ImportanceBias(String),
    ContentTypeBias(String),
}

impl Entity {
    pub fn kind(&self) -> &'static str {
        match self {
            Entity::Topic(_) => "topic",
            Entity::Category(_) => "category",
            Entity::Source(_) => "source",
            Entity::Author(_) => "author",
            Entity::ImportanceBias(_) => "importance_bias",
            Entity::ContentTypeBias(_) => "content_type_bias",
        }
    }

    pub fn id(&self) -> String {
        match self {
            Entity::Topic(s) | Entity::Category(s) | Entity::ImportanceBias(s) | Entity::ContentTypeBias(s) => s.clone(),
            Entity::Source(n) | Entity::Author(n) => n.to_string(),
        }
    }

    pub fn from_parts(kind: &str, id: &str) -> Option<Entity> {
        Some(match kind {
            "topic" => Entity::Topic(id.into()),
            "category" => Entity::Category(id.into()),
            "source" => Entity::Source(id.parse().ok()?),
            "author" => Entity::Author(id.parse().ok()?),
            "importance_bias" => Entity::ImportanceBias(id.into()),
            "content_type_bias" => Entity::ContentTypeBias(id.into()),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Liked,
    Disliked,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub subtopic: Option<String>,
    pub category: Option<String>,
    pub source_ids: Vec<i64>,
    pub author_ids: Vec<i64>,
}

pub fn subtopic_key(subtopic: &str) -> Option<String> {
    let key = subtopic.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    (!key.is_empty()).then_some(key)
}

const CATEGORY_SHARE: f64 = 0.5;

fn topic_changes(s: &Snapshot, change: f64) -> Vec<(Entity, f64)> {
    let sub = s.subtopic.as_deref().and_then(subtopic_key).map(|k| (Entity::Topic(k), change));
    let cat = s.category.clone().map(|c| (Entity::Category(c), change * CATEGORY_SHARE));
    sub.into_iter().chain(cat).collect()
}

fn each_source(s: &Snapshot, change: f64) -> Vec<(Entity, f64)> {
    s.source_ids.iter().map(|id| (Entity::Source(*id), change)).collect()
}

fn each_author(s: &Snapshot, change: f64) -> Vec<(Entity, f64)> {
    s.author_ids.iter().map(|id| (Entity::Author(*id), change)).collect()
}

pub fn changes(reason: Reason, s: &Snapshot) -> Vec<(Entity, f64)> {
    let importance_key = s.subtopic.as_deref().and_then(subtopic_key).or_else(|| s.category.clone());
    match reason {
        Reason::MoreLikeThis => topic_changes(s, 1.0),
        Reason::GreatWriter => each_author(s, 1.0),
        Reason::TrustedSource => each_source(s, 1.0),
        Reason::Important => importance_key.map(|k| vec![(Entity::ImportanceBias(k), 0.5)]).unwrap_or_default(),
        Reason::DontCare => importance_key.map(|k| vec![(Entity::ImportanceBias(k), -0.5)]).unwrap_or_default(),
        Reason::Boring => [topic_changes(s, -1.0), each_author(s, -0.5)].concat(),
        Reason::WrongTopic => topic_changes(s, -1.5),
        Reason::PoorQuality => [each_source(s, -1.0), each_author(s, -1.0)].concat(),
        Reason::AlreadyKnew => each_source(s, -0.3),
        Reason::TooLong => s.category.clone().map(|c| vec![(Entity::ContentTypeBias(c), -0.5)]).unwrap_or_default(),
        Reason::QuickExit => topic_changes(s, -0.3),
        Reason::LongRead => topic_changes(s, 0.2),
    }
}

pub fn profile_membership(reason: Reason) -> Option<ProfileKind> {
    match reason {
        Reason::MoreLikeThis => Some(ProfileKind::Liked),
        Reason::WrongTopic => Some(ProfileKind::Disliked),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub eta: f64,
    pub implicit_divisor: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Weight {
    pub weight: f64,
    pub n_obs: i64,
}

pub fn step(w: Weight, change: f64, eta: f64) -> Weight {
    Weight { weight: w.weight + eta * change / (1.0 + w.n_obs as f64).sqrt(), n_obs: w.n_obs + 1 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Explicit,
    Implicit,
    Onboarding,
}

impl Kind {
    pub fn slug(self) -> &'static str {
        match self {
            Kind::Explicit => "explicit",
            Kind::Implicit => "implicit",
            Kind::Onboarding => "onboarding",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        [Kind::Explicit, Kind::Implicit, Kind::Onboarding].into_iter().find(|k| k.slug() == s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub kind: Kind,
    pub cluster_id: Option<i64>,
    pub article_id: Option<i64>,
    pub reason: Reason,
    pub value: f64,
    pub undo: bool,
    pub snapshot: Snapshot,
    pub centroid: Option<Vec<f32>>,
    pub at: i64,
}

pub fn rate(reason: Reason, r: &Rates) -> f64 {
    if reason.is_implicit() {
        r.eta / r.implicit_divisor.max(1.0)
    } else {
        r.eta
    }
}

pub type Weights = BTreeMap<Entity, Weight>;

pub fn apply(weights: &mut Weights, e: &Event, r: &Rates) {
    let eta = rate(e.reason, r);
    for (entity, change) in changes(e.reason, &e.snapshot) {
        let current = weights.get(&entity).copied().unwrap_or_default();
        weights.insert(entity, step(current, change * e.value, eta));
    }
}

fn same_tap(a: &Event, b: &Event) -> bool {
    a.kind == b.kind && a.cluster_id == b.cluster_id && a.article_id == b.article_id && a.reason == b.reason
}

pub fn active_taps(events: &[Event]) -> Vec<(Reason, Option<i64>)> {
    effective(events).iter().filter(|e| e.kind == Kind::Explicit).map(|e| (e.reason, e.article_id)).collect()
}

pub fn dismissed(events: &[Event]) -> bool {
    effective(events).iter().any(|e| e.kind == Kind::Explicit && e.reason.dismisses())
}

pub fn has_rating(events: &[Event]) -> bool {
    effective(events).iter().any(|e| e.kind == Kind::Explicit)
}

pub fn profile_inputs(events: &[Event]) -> (Vec<Rated>, BTreeMap<String, usize>) {
    let counted: Vec<&Event> = effective(events).into_iter().filter(|e| e.kind != Kind::Implicit).collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for category in counted.iter().filter_map(|e| e.snapshot.category.clone()) {
        *counts.entry(category).or_default() += 1;
    }
    let rated = counted
        .iter()
        .filter_map(|e| {
            Some(Rated {
                category: e.snapshot.category.clone()?,
                kind: profile_membership(e.reason)?,
                centroid: e.centroid.clone()?,
                at: e.at,
            })
        })
        .collect();
    (rated, counts)
}

pub fn effective(events: &[Event]) -> Vec<&Event> {
    let mut kept: Vec<&Event> = Vec::new();
    for e in events {
        if e.undo {
            if let Some(i) = kept.iter().rposition(|k| same_tap(k, e)) {
                kept.remove(i);
            }
        } else {
            kept.push(e);
        }
    }
    kept
}

pub fn is_active(events: &[Event], probe: &Event) -> bool {
    effective(events).iter().any(|e| same_tap(e, probe))
}

pub fn replay(events: &[Event], r: &Rates) -> Weights {
    let mut weights = Weights::new();
    for e in effective(events) {
        apply(&mut weights, e, r);
    }
    weights
}

fn learned(w: &Weights, e: &Entity) -> Option<Weight> {
    w.get(e).copied().filter(|x| x.n_obs > 0)
}

pub fn topic_weight(w: &Weights, subtopic: Option<&str>, category: &str) -> f64 {
    subtopic
        .and_then(subtopic_key)
        .and_then(|k| learned(w, &Entity::Topic(k)))
        .or_else(|| learned(w, &Entity::Category(category.into())))
        .map_or(0.0, |x| x.weight)
}

pub fn importance_bias(w: &Weights, subtopic: Option<&str>, category: &str) -> f64 {
    subtopic
        .and_then(subtopic_key)
        .and_then(|k| learned(w, &Entity::ImportanceBias(k)))
        .or_else(|| learned(w, &Entity::ImportanceBias(category.into())))
        .map_or(0.0, |x| x.weight)
}

pub fn mean_weight(w: &Weights, entities: &[Entity]) -> f64 {
    if entities.is_empty() {
        return 0.0;
    }
    entities.iter().map(|e| w.get(e).map_or(0.0, |x| x.weight)).sum::<f64>() / entities.len() as f64
}

pub fn content_type_bias(w: &Weights, category: &str) -> f64 {
    w.get(&Entity::ContentTypeBias(category.into())).map_or(0.0, |x| x.weight)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visit {
    pub dwell_ms: i64,
    pub words: i64,
    pub rated: bool,
    pub page_closed: bool,
    pub followed_link: bool,
}

pub fn implicit(v: &Visit, quick_exit_ms: i64, long_min_ms: i64) -> Option<Reason> {
    if v.rated || v.dwell_ms <= 0 {
        return None;
    }
    let reading_ms = (v.words.max(0) as f64 / 250.0 * 60_000.0 * 0.4) as i64;
    if v.dwell_ms < quick_exit_ms {
        (v.page_closed && !v.followed_link).then_some(Reason::QuickExit)
    } else if v.dwell_ms >= long_min_ms.max(reading_ms) {
        Some(Reason::LongRead)
    } else {
        None
    }
}

pub fn from_label(importance: i64, category_none: bool) -> Option<(Reason, f64)> {
    match importance {
        7..=10 => Some((Reason::MoreLikeThis, (importance - 6) as f64 / 4.0)),
        1..=3 => Some((if category_none { Reason::WrongTopic } else { Reason::Boring }, (4 - importance) as f64 / 3.0)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rated {
    pub category: String,
    pub kind: ProfileKind,
    pub centroid: Vec<f32>,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuiltProfile {
    pub category: String,
    pub kind: ProfileKind,
    pub vector: Vec<f32>,
    pub ratings: usize,
}

fn weighted_mean(items: &[&Rated], now: i64, half_life_secs: f64) -> Option<Vec<f32>> {
    let dim = items.first()?.centroid.len();
    let mut sum = vec![0f64; dim];
    for r in items.iter().filter(|r| r.centroid.len() == dim) {
        let w = 0.5_f64.powf((now - r.at).max(0) as f64 / half_life_secs.max(1.0));
        for (s, x) in sum.iter_mut().zip(&r.centroid) {
            *s += w * f64::from(*x);
        }
    }
    let as_f32: Vec<f32> = sum.into_iter().map(|x| x as f32).collect();
    normalize(&as_f32)
}

pub fn build_profiles(rated: &[Rated], ratings_per_category: &BTreeMap<String, usize>, now: i64, half_life_days: f64, min_ratings: usize) -> Vec<BuiltProfile> {
    let half_life_secs = half_life_days * 86_400.0;
    let mut out = Vec::new();
    for (category, count) in ratings_per_category.iter().filter(|(_, n)| **n >= min_ratings) {
        for kind in [ProfileKind::Liked, ProfileKind::Disliked] {
            let items: Vec<&Rated> = rated.iter().filter(|r| &r.category == category && r.kind == kind).collect();
            if let Some(vector) = weighted_mean(&items, now, half_life_secs) {
                out.push(BuiltProfile { category: category.clone(), kind, vector, ratings: *count });
            }
        }
    }
    out
}

pub fn onboarding_sample(candidates: &[(i64, String, String)], n: usize) -> Vec<i64> {
    let mut buckets: BTreeMap<&str, Vec<&(i64, String, String)>> = BTreeMap::new();
    for c in candidates {
        buckets.entry(c.1.as_str()).or_default().push(c);
    }
    for bucket in buckets.values_mut() {
        let mut by_type: BTreeMap<&str, Vec<&(i64, String, String)>> = BTreeMap::new();
        for c in bucket.iter() {
            by_type.entry(c.2.as_str()).or_default().push(c);
        }
        let mut interleaved = Vec::new();
        let longest = by_type.values().map(Vec::len).max().unwrap_or(0);
        for i in 0..longest {
            interleaved.extend(by_type.values().filter_map(|v| v.get(i).copied()));
        }
        *bucket = interleaved;
    }
    let longest = buckets.values().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..longest {
        for bucket in buckets.values() {
            if let Some(c) = bucket.get(i) {
                if out.len() < n {
                    out.push(c.0);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rates = Rates { eta: 0.3, implicit_divisor: 3.0 };

    fn snap() -> Snapshot {
        Snapshot { subtopic: Some(" Path of Exile 2 League ".into()), category: Some("games".into()), source_ids: vec![4, 5], author_ids: vec![9] }
    }

    fn ev(reason: Reason, undo: bool) -> Event {
        Event {
            kind: Kind::Explicit,
            cluster_id: Some(1),
            article_id: None,
            reason,
            value: 1.0,
            undo,
            snapshot: snap(),
            centroid: None,
            at: 0,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn dismissal_follows_active_negative_taps() {
        let boring = ev(Reason::Boring, false);
        let undo = ev(Reason::Boring, true);
        let liked = ev(Reason::MoreLikeThis, false);
        let onboarding = Event { kind: Kind::Onboarding, ..boring.clone() };
        let cases: Vec<(Vec<Event>, bool, bool)> = vec![
            (vec![], false, false),
            (vec![liked.clone()], false, true),
            (vec![boring.clone()], true, true),
            (vec![boring.clone(), undo.clone()], false, false),
            (vec![boring.clone(), ev(Reason::WrongTopic, false), undo], true, true),
            (vec![onboarding.clone()], false, false),
            (vec![Event { kind: Kind::Implicit, ..ev(Reason::QuickExit, false) }], false, false),
        ];
        for (events, dismissed_expected, rated_expected) in cases {
            assert_eq!(dismissed(&events), dismissed_expected, "{events:?}");
            assert_eq!(has_rating(&events), rated_expected, "{events:?}");
        }
        assert!(!is_active(&[onboarding], &boring));
        assert_eq!(
            active_taps(&[liked, ev(Reason::TrustedSource, false), ev(Reason::TrustedSource, true)]),
            vec![(Reason::MoreLikeThis, None)]
        );
    }

    #[test]
    fn profile_inputs_count_ratings_and_keep_members() {
        let with = |reason, kind, centroid: Option<Vec<f32>>| Event { kind, centroid, ..ev(reason, false) };
        let events = vec![
            with(Reason::MoreLikeThis, Kind::Explicit, Some(vec![1.0, 0.0])),
            with(Reason::WrongTopic, Kind::Onboarding, Some(vec![0.0, 1.0])),
            with(Reason::Boring, Kind::Explicit, Some(vec![0.0, 1.0])),
            with(Reason::MoreLikeThis, Kind::Explicit, None),
            with(Reason::LongRead, Kind::Implicit, Some(vec![1.0, 0.0])),
        ];
        let (rated, counts) = profile_inputs(&events);
        assert_eq!(counts.get("games"), Some(&4));
        assert_eq!(rated.iter().map(|r| r.kind).collect::<Vec<_>>(), vec![ProfileKind::Liked, ProfileKind::Disliked]);
        let (none, empty) = profile_inputs(&[]);
        assert!(none.is_empty() && empty.is_empty());
    }

    #[test]
    fn reason_slugs_round_trip() {
        for r in [STORY_REASONS.as_slice(), SOURCE_REASONS.as_slice(), &[Reason::QuickExit, Reason::LongRead]].concat() {
            assert_eq!(Reason::parse(r.slug()), Some(r));
        }
        assert_eq!(Reason::parse("nope"), None);
        assert!(Reason::Boring.dismisses() && !Reason::MoreLikeThis.dismisses() && !Reason::TooLong.dismisses());
    }

    #[test]
    fn changes_table() {
        let topic = Entity::Topic("path of exile 2 league".into());
        let cat = Entity::Category("games".into());
        let cases: Vec<(Reason, Vec<(Entity, f64)>)> = vec![
            (Reason::MoreLikeThis, vec![(topic.clone(), 1.0), (cat.clone(), 0.5)]),
            (Reason::GreatWriter, vec![(Entity::Author(9), 1.0)]),
            (Reason::TrustedSource, vec![(Entity::Source(4), 1.0), (Entity::Source(5), 1.0)]),
            (Reason::Important, vec![(Entity::ImportanceBias("path of exile 2 league".into()), 0.5)]),
            (Reason::DontCare, vec![(Entity::ImportanceBias("path of exile 2 league".into()), -0.5)]),
            (Reason::Boring, vec![(topic.clone(), -1.0), (cat.clone(), -0.5), (Entity::Author(9), -0.5)]),
            (Reason::WrongTopic, vec![(topic.clone(), -1.5), (cat.clone(), -0.75)]),
            (Reason::PoorQuality, vec![(Entity::Source(4), -1.0), (Entity::Source(5), -1.0), (Entity::Author(9), -1.0)]),
            (Reason::AlreadyKnew, vec![(Entity::Source(4), -0.3), (Entity::Source(5), -0.3)]),
            (Reason::TooLong, vec![(Entity::ContentTypeBias("games".into()), -0.5)]),
            (Reason::QuickExit, vec![(topic.clone(), -0.3), (cat.clone(), -0.15)]),
            (Reason::LongRead, vec![(topic, 0.2), (cat, 0.1)]),
        ];
        for (reason, expected) in cases {
            assert_eq!(changes(reason, &snap()), expected, "{reason:?}");
        }
        let bare = Snapshot { category: Some("games".into()), ..Snapshot::default() };
        assert_eq!(changes(Reason::Important, &bare), vec![(Entity::ImportanceBias("games".into()), 0.5)]);
        assert!(changes(Reason::TooLong, &Snapshot::default()).is_empty());
    }

    #[test]
    fn step_damps_by_observations() {
        let w1 = step(Weight::default(), 1.0, 0.3);
        assert!(close(w1.weight, 0.3) && w1.n_obs == 1);
        let w2 = step(w1, 1.0, 0.3);
        assert!(close(w2.weight, 0.3 + 0.3 / 2f64.sqrt()));
        let w3 = step(w2, -1.0, 0.3);
        assert!(close(w3.weight, w2.weight - 0.3 / 3f64.sqrt()));
    }

    #[test]
    fn implicit_uses_a_third_of_the_rate() {
        let mut w = Weights::new();
        apply(&mut w, &ev(Reason::QuickExit, false), &R);
        let t = w[&Entity::Topic("path of exile 2 league".into())];
        assert!(close(t.weight, -0.3 * 0.1));
    }

    #[test]
    fn undo_cancels_exactly_and_replay_matches_incremental() {
        let events = vec![ev(Reason::MoreLikeThis, false), ev(Reason::Boring, false), ev(Reason::MoreLikeThis, true)];
        let replayed = replay(&events, &R);
        let mut only_boring = Weights::new();
        apply(&mut only_boring, &ev(Reason::Boring, false), &R);
        assert_eq!(replayed, only_boring);

        let plain = vec![ev(Reason::MoreLikeThis, false), ev(Reason::TrustedSource, false), ev(Reason::LongRead, false)];
        let mut incremental = Weights::new();
        plain.iter().for_each(|e| apply(&mut incremental, e, &R));
        assert_eq!(replay(&plain, &R), incremental);

        assert!(!is_active(&events, &ev(Reason::MoreLikeThis, false)));
        assert!(is_active(&events, &ev(Reason::Boring, false)));
        let undo_nothing = vec![ev(Reason::Important, true)];
        assert!(replay(&undo_nothing, &R).is_empty());
    }

    #[test]
    fn lookups_fall_back_and_average() {
        let mut w = Weights::new();
        assert_eq!(topic_weight(&w, Some("x"), "games"), 0.0);
        w.insert(Entity::Category("games".into()), Weight { weight: -0.2, n_obs: 1 });
        assert!(close(topic_weight(&w, Some("x"), "games"), -0.2));
        w.insert(Entity::Topic("x".into()), Weight { weight: 0.0, n_obs: 0 });
        assert!(close(topic_weight(&w, Some("X "), "games"), -0.2));
        w.insert(Entity::Topic("x".into()), Weight { weight: 0.4, n_obs: 2 });
        assert!(close(topic_weight(&w, Some("X "), "games"), 0.4));
        assert!(close(topic_weight(&w, None, "games"), -0.2));

        w.insert(Entity::ImportanceBias("games".into()), Weight { weight: -0.15, n_obs: 1 });
        assert!(close(importance_bias(&w, Some("x"), "games"), -0.15));
        w.insert(Entity::ImportanceBias("x".into()), Weight { weight: 0.3, n_obs: 2 });
        assert!(close(importance_bias(&w, Some("x"), "games"), 0.3));

        w.insert(Entity::Source(1), Weight { weight: 0.6, n_obs: 1 });
        assert!(close(mean_weight(&w, &[Entity::Source(1), Entity::Source(2)]), 0.3));
        assert_eq!(mean_weight(&w, &[]), 0.0);
        assert_eq!(content_type_bias(&w, "games"), 0.0);
    }

    #[test]
    fn implicit_table() {
        let cases = [
            (5_000, 500, false, true, false, Some(Reason::QuickExit)),
            (9_999, 500, false, true, false, Some(Reason::QuickExit)),
            (5_000, 500, false, false, false, None),
            (5_000, 500, false, true, true, None),
            (30_000, 500, false, true, false, None),
            (60_000, 100, false, true, false, Some(Reason::LongRead)),
            (60_000, 100, false, false, false, Some(Reason::LongRead)),
            (60_000, 100, false, true, true, Some(Reason::LongRead)),
            (60_000, 2_000, false, true, false, None),
            (192_000, 2_000, false, true, false, Some(Reason::LongRead)),
            (5_000, 500, true, true, false, None),
            (0, 500, false, true, false, None),
        ];
        for (dwell_ms, words, rated, page_closed, followed_link, expected) in cases {
            let v = Visit { dwell_ms, words, rated, page_closed, followed_link };
            assert_eq!(implicit(&v, 10_000, 60_000), expected, "{v:?}");
        }
    }

    #[test]
    fn from_label_table() {
        let cases = [
            (10, false, Some((Reason::MoreLikeThis, 1.0))),
            (7, false, Some((Reason::MoreLikeThis, 0.25))),
            (6, false, None),
            (4, true, None),
            (3, false, Some((Reason::Boring, 1.0 / 3.0))),
            (1, false, Some((Reason::Boring, 1.0))),
            (1, true, Some((Reason::WrongTopic, 1.0))),
            (0, false, None),
            (11, false, None),
        ];
        for (imp, none, expected) in cases {
            let got = from_label(imp, none);
            match (got, expected) {
                (Some((r, v)), Some((er, evv))) => assert!(r == er && close(v, evv), "{imp} {none}"),
                (g, e) => assert_eq!(g, e, "{imp} {none}"),
            }
        }
    }

    fn rated(cat: &str, kind: ProfileKind, v: &[f32], at: i64) -> Rated {
        Rated { category: cat.into(), kind, centroid: v.to_vec(), at }
    }

    #[test]
    fn build_profiles_needs_enough_ratings_and_weights_recent() {
        let now = 1_000 * 86_400;
        let items = vec![
            rated("games", ProfileKind::Liked, &[1.0, 0.0], now),
            rated("games", ProfileKind::Liked, &[0.0, 1.0], now - 600 * 86_400),
            rated("games", ProfileKind::Disliked, &[-1.0, 0.0], now),
            rated("math", ProfileKind::Liked, &[0.0, 1.0], now),
        ];
        let counts: BTreeMap<String, usize> = [("games".to_string(), 12), ("math".to_string(), 3)].into();
        let built = build_profiles(&items, &counts, now, 60.0, 10);
        assert_eq!(built.len(), 2);
        let liked = built.iter().find(|b| b.kind == ProfileKind::Liked).expect("liked");
        assert_eq!(liked.category, "games");
        assert!(liked.vector[0] > 0.99, "recent rating dominates: {:?}", liked.vector);
        assert!(built.iter().all(|b| b.category == "games" && b.ratings == 12));
        assert!(build_profiles(&[], &counts, now, 60.0, 10).is_empty());
    }

    #[test]
    fn onboarding_spreads_categories_and_types() {
        let c = |id, cat: &str, t: &str| (id, cat.to_string(), t.to_string());
        let cands = vec![
            c(1, "a", "report"),
            c(2, "a", "report"),
            c(3, "a", "analysis"),
            c(4, "b", "report"),
            c(5, "c", "feature"),
            c(6, "a", "report"),
        ];
        assert_eq!(onboarding_sample(&cands, 4), vec![3, 4, 5, 1]);
        assert_eq!(onboarding_sample(&cands, 10).len(), 6);
        assert!(onboarding_sample(&[], 5).is_empty());
    }

    #[test]
    fn entity_parts_round_trip() {
        for e in [
            Entity::Topic("x y".into()),
            Entity::Category("games".into()),
            Entity::Source(4),
            Entity::Author(9),
            Entity::ImportanceBias("x".into()),
            Entity::ContentTypeBias("games".into()),
        ] {
            assert_eq!(Entity::from_parts(e.kind(), &e.id()), Some(e));
        }
        assert_eq!(Entity::from_parts("source", "abc"), None);
        assert_eq!(Entity::from_parts("bogus", "1"), None);
    }
}
