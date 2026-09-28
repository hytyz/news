use news_core::cluster::{lead_article, LeadCandidate};
use news_core::extract::has_full_text;
use news_core::labels::story_labels;

use crate::db::{CardRow, MemberRow, Story};
use crate::ui::{flags, Card};

fn sources_label(lead_source: &str, author: Option<&str>, source_count: i64) -> String {
    let byline = author.map(|a| format!(" · {a}")).unwrap_or_default();
    match source_count {
        n if n > 2 => format!("{lead_source}{byline} + {} others", n - 1),
        2 => format!("{lead_source}{byline} + 1 other"),
        _ => format!("{lead_source}{byline}"),
    }
}

fn candidate(m: &MemberRow) -> LeadCandidate {
    LeadCandidate {
        id: m.id,
        primary: m.primary_source != 0,
        full_text: has_full_text(&m.content_origin, m.fetch_note.as_deref()),
        chars: usize::try_from(m.chars).unwrap_or(0),
    }
}

pub struct Context<'a> {
    pub category_names: &'a [(String, String)],
    pub why: &'a [(i64, String)],
}

pub fn cards(rows: &[CardRow], members: &[MemberRow], ctx: &Context<'_>) -> Vec<Card> {
    rows.iter()
        .filter_map(|r| {
            let own: Vec<&MemberRow> = members.iter().filter(|m| m.cluster_id == r.id).collect();
            let candidates: Vec<LeadCandidate> = own.iter().map(|m| candidate(m)).collect();
            let lead_id = lead_article(&candidates)?;
            let lead = own.iter().find(|m| m.id == lead_id)?;
            let types: Vec<String> = r.content_types.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            let source_flags = flags(r.state_media, r.state_aligned, r.paywalled, r.primary_source, r.opinion_default);
            let category = r.category.as_deref().map(|slug| {
                ctx.category_names
                    .iter()
                    .find(|(s, _)| s == slug)
                    .map_or_else(|| slug.to_string(), |(_, name)| name.clone())
            });
            Some(Card {
                id: r.id,
                title: r.synth_headline.clone().unwrap_or_else(|| lead.title.clone()),
                updated: news_core::synth::is_updated(r.seen_version, r.latest_version),
                lead: lead.lead.clone(),
                sources: sources_label(&lead.source_name, lead.author_name.as_deref(), r.source_count),
                latest_at: r.latest_at,
                category,
                labels: story_labels(source_flags, &types),
                why: ctx.why.iter().find(|(id, _)| *id == r.id).map(|(_, j)| j.clone()),
                is_read: r.is_read != 0,
                saved: r.saved != 0,
                removed: r.removed != 0,
            })
        })
        .collect()
}

pub fn split_lead(articles: &[Story]) -> Option<(&Story, Vec<&Story>)> {
    let candidates: Vec<LeadCandidate> = articles
        .iter()
        .map(|s| LeadCandidate {
            id: s.id,
            primary: s.primary_source != 0,
            full_text: has_full_text(&s.content_origin, s.fetch_note.as_deref()),
            chars: s.content_text.as_deref().map_or(0, |t| t.chars().count()),
        })
        .collect();
    let lead_id = lead_article(&candidates)?;
    let lead = articles.iter().find(|s| s.id == lead_id)?;
    let others = articles.iter().filter(|s| s.id != lead_id).collect();
    Some((lead, others))
}
