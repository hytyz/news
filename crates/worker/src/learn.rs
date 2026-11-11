use news_core::embed::{decode_i8, encode_i8};
use news_core::feedback::{
    apply, build_profiles, changes, dismissed, from_label, has_rating, implicit, is_active, profile_inputs, replay, Event, Kind,
    ProfileKind, Rates, Reason, Snapshot, Visit,
};
use worker::{D1Database, Result};

use crate::db;

pub struct Tap {
    pub kind: Kind,
    pub cluster_id: i64,
    pub article_id: Option<i64>,
    pub reason: Reason,
    pub value: f64,
}

fn event(row: &db::FeedbackRow) -> Option<Event> {
    Some(Event {
        kind: Kind::parse(&row.kind)?,
        cluster_id: row.cluster_id,
        article_id: row.article_id,
        reason: Reason::parse(&row.reason)?,
        value: row.value,
        undo: row.undo,
        snapshot: Snapshot {
            subtopic: row.subtopic.clone(),
            category: row.category.clone(),
            source_ids: row.source_ids.clone(),
            author_ids: row.author_ids.clone(),
        },
        centroid: row.centroid.as_deref().and_then(decode_i8),
        at: row.created_at,
    })
}

fn snapshot_of(row: &db::SnapshotRow) -> Snapshot {
    Snapshot {
        subtopic: row.subtopic.clone(),
        category: row.category.clone(),
        source_ids: row.source_ids.clone(),
        author_ids: row.author_ids.clone(),
    }
}

pub async fn rates(db: &D1Database) -> Result<Rates> {
    Ok(Rates { eta: db::setting(db, "learning_rate").await?, implicit_divisor: db::setting(db, "implicit_rate_divisor").await? })
}

pub async fn events(db: &D1Database, cluster_id: Option<i64>, with_centroid: bool) -> Result<Vec<Event>> {
    Ok(db::feedback(db, cluster_id, with_centroid).await?.iter().filter_map(event).collect())
}

pub async fn replay_all(db: &D1Database, now: i64) -> Result<usize> {
    let all = events(db, None, false).await?;
    let weights = replay(&all, &rates(db).await?);
    db::replace_weights(db, &weights, now).await?;
    Ok(weights.len())
}

pub async fn record(db: &D1Database, tap: &Tap, now: i64) -> Result<bool> {
    let Some(snap_row) = db::snapshot(db, tap.cluster_id, tap.article_id).await? else {
        return Ok(false);
    };
    let mut history = events(db, Some(tap.cluster_id), false).await?;
    let mut e = Event {
        kind: tap.kind,
        cluster_id: Some(tap.cluster_id),
        article_id: tap.article_id,
        reason: tap.reason,
        value: tap.value,
        undo: false,
        snapshot: snapshot_of(&snap_row),
        centroid: None,
        at: now,
    };
    e.undo = tap.kind != Kind::Implicit && is_active(&history, &e);
    db::insert_feedback(
        db,
        &[db::NewFeedback {
            cluster_id: e.cluster_id,
            article_id: e.article_id,
            kind: e.kind.slug(),
            reason: e.reason.slug(),
            value: e.value,
            undo: e.undo,
            snapshot: &snap_row,
            now,
        }],
    )
    .await?;
    if e.undo {
        replay_all(db, now).await?;
    } else {
        let mut weights = db::weights(db).await?;
        apply(&mut weights, &e, &rates(db).await?);
        let touched: Vec<_> = changes(e.reason, &e.snapshot)
            .into_iter()
            .filter_map(|(entity, _)| weights.get(&entity).map(|w| (entity, *w)))
            .collect();
        db::upsert_weights(db, &touched, now).await?;
    }
    let undo = e.undo;
    history.push(e);
    if tap.kind == Kind::Explicit {
        db::set_dismissed(db, tap.cluster_id, dismissed(&history)).await?;
    }
    Ok(!undo)
}

pub async fn active(db: &D1Database, cluster_id: i64) -> Result<Vec<(Reason, Option<i64>)>> {
    Ok(news_core::feedback::active_taps(&events(db, Some(cluster_id), false).await?))
}

pub struct Dwell {
    pub ms: i64,
    pub page_closed: bool,
    pub followed_link: bool,
}

pub async fn dwell(db: &D1Database, cluster_id: i64, d: &Dwell, now: i64) -> Result<Option<Reason>> {
    let dwell_ms = d.ms;
    let Some(state) = db::dwell_state(db, cluster_id).await? else {
        return Ok(None);
    };
    if state.implicit_done != 0 {
        db::record_dwell(db, cluster_id, dwell_ms, true).await?;
        return Ok(None);
    }
    let rated = has_rating(&events(db, Some(cluster_id), false).await?);
    let quick: i64 = db::setting(db, "quick_exit_ms").await?;
    let long: i64 = db::setting(db, "long_dwell_min_ms").await?;
    let visit = Visit { dwell_ms, words: state.words, rated, page_closed: d.page_closed, followed_link: d.followed_link };
    let signal = implicit(&visit, quick, long);
    if let Some(reason) = signal {
        record(db, &Tap { kind: Kind::Implicit, cluster_id, article_id: None, reason, value: 1.0 }, now).await?;
    }
    db::record_dwell(db, cluster_id, dwell_ms, signal.is_some()).await?;
    Ok(signal)
}

pub async fn import_labels(db: &D1Database, now: i64) -> Result<usize> {
    let pending = db::labels_to_import(db).await?;
    let mut rows: Vec<(db::SnapshotRow, Reason, f64, i64, i64)> = Vec::new();
    for label in &pending {
        let none = label.category == news_core::classify::NO_CATEGORY;
        let Some((reason, value)) = from_label(label.importance, none) else {
            continue;
        };
        let Some(mut snap) = db::snapshot(db, label.cluster_id, Some(label.article_id)).await? else {
            continue;
        };
        if !none {
            snap.category = Some(label.category.clone());
        }
        rows.push((snap, reason, value, label.cluster_id, label.article_id));
    }
    let inserts: Vec<db::NewFeedback> = rows
        .iter()
        .map(|(snap, reason, value, cluster_id, article_id)| db::NewFeedback {
            cluster_id: Some(*cluster_id),
            article_id: Some(*article_id),
            kind: Kind::Onboarding.slug(),
            reason: reason.slug(),
            value: *value,
            undo: false,
            snapshot: snap,
            now,
        })
        .collect();
    for chunk in inserts.chunks(50) {
        db::insert_feedback(db, chunk).await?;
    }
    replay_all(db, now).await?;
    Ok(inserts.len())
}

pub async fn rebuild_profiles(db: &D1Database, now: i64) -> Result<usize> {
    let all = events(db, None, true).await?;
    let (rated, counts) = profile_inputs(&all);
    let min: usize = db::setting(db, "profile_min_ratings").await?;
    let half_life: f64 = db::setting(db, "profile_half_life_days").await?;
    let built: Vec<(String, &'static str, Vec<u8>, i64)> = build_profiles(&rated, &counts, now, half_life, min)
        .into_iter()
        .map(|p| {
            let kind = match p.kind {
                ProfileKind::Liked => "liked",
                ProfileKind::Disliked => "disliked",
            };
            (p.category, kind, encode_i8(&p.vector), i64::try_from(p.ratings).unwrap_or(i64::MAX))
        })
        .collect();
    db::replace_learned_profiles(db, &built, now).await?;
    Ok(built.len())
}
