use news_core::extract::snippet;
use news_core::feedback::{Kind, Reason, DISMISS_REASONS, SOURCE_REASONS, STORY_REASONS};
use news_core::html::{escape, query_string};
use news_core::labels::{source_labels, story_labels, Label, SourceFlags};
use news_core::timefmt::relative;

use news_core::synth::Segment;
use serde_json::Value;

use crate::db::{parse_images, SourceHealth, Story, Translation};
use news_core::translate::{display, Display};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Ten,
    Latest,
    Archive,
    Settings,
    Other,
}

const NAV: [(Screen, &str, &str); 4] = [
    (Screen::Ten, "/", "ten"),
    (Screen::Latest, "/latest", "latest"),
    (Screen::Archive, "/archive", "archive"),
    (Screen::Settings, "/settings", "settings"),
];

fn nav(active: Screen) -> String {
    let links: String = NAV
        .iter()
        .map(|(screen, href, label)| {
            let class = if *screen == active { r#" class="active""# } else { "" };
            format!(r#"<a href="{href}"{class}>{label}</a>"#)
        })
        .collect();
    format!(
        r#"<nav>
	<div class="links">{links}</div>
	<div class="nav-right">
		<input type="checkbox" class="theme-toggle" id="theme-toggle" aria-label="Toggle light mode" />
	</div>
</nav>"#
    )
}

pub fn layout(title: &str, active: Screen, body: &str) -> String {
    let title = escape(title);
    let nav = nav(active);
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
	<meta charset="utf-8" />
	<title>{title} · news</title>
	<meta name="viewport" content="width=device-width, initial-scale=1" />
	<link rel="manifest" href="/manifest.json" crossorigin="use-credentials" />
	<meta name="theme-color" content="#0f6b32" />
	<link rel="icon" href="/favicon.svg" />
	<link rel="apple-touch-icon" href="/apple-touch-icon.png" />
	<link rel="stylesheet" href="/app.css" />
	<script>
		(function () {{
			try {{
				var stored = localStorage.getItem('theme');
				if (stored === 'light' || stored === 'dark') {{
					document.documentElement.setAttribute('data-theme', stored);
				}}
			}} catch (e) {{}}
		}})();
	</script>
	<script src="/app.js" defer></script>
</head>
<body>
{nav}
{body}
</body>
</html>"##
    )
}

pub fn flags(sm: i64, sa: i64, pw: i64, ps: i64, od: i64) -> SourceFlags {
    SourceFlags {
        state_media: sm != 0,
        state_aligned: sa != 0,
        paywalled: pw != 0,
        primary_source: ps != 0,
        opinion_default: od != 0,
    }
}

fn labels_html(labels: &[Label]) -> String {
    labels
        .iter()
        .map(|l| {
            let class = if l.is_caution() { "pill muted" } else { "pill" };
            format!(r#"<span class="{class}">{}</span>"#, l.text())
        })
        .collect()
}

fn state_pills(is_read: bool, saved: bool, removed: bool) -> String {
    [(removed, "removed"), (saved, "saved"), (is_read, "read")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, t)| format!(r#"<span class="pill">{t}</span>"#))
        .collect()
}

fn action_form(id: i64, action: &str, label: &str, next: &str, card: Option<&str>) -> String {
    let data = card.map(|c| format!(r#" data-card="{c}""#)).unwrap_or_default();
    format!(
        r#"<form method="post" action="/story/{id}/{action}"{data}><input type="hidden" name="next" value="{next}" /><button type="submit" class="btn btn-small">{label}</button></form>"#,
        next = escape(next),
    )
}

pub type Taps = [(Reason, Option<i64>)];

fn chip(cluster_id: i64, reason: Reason, article_id: Option<i64>, kind: Kind, on: bool, next: &str) -> String {
    let article = article_id
        .map(|a| format!(r#"<input type="hidden" name="article" value="{a}" />"#))
        .unwrap_or_default();
    format!(
        r#"<form method="post" action="/story/{cluster_id}/feedback" data-toggle><input type="hidden" name="reason" value="{slug}" /><input type="hidden" name="kind" value="{kind}" />{article}<input type="hidden" name="next" value="{next}" /><button type="submit" class="btn btn-small chip-toggle" aria-pressed="{on}">{label}</button></form>"#,
        slug = reason.slug(),
        kind = kind.slug(),
        next = escape(next),
        label = reason.label(),
    )
}

pub fn chips(cluster_id: i64, reasons: &[Reason], article_id: Option<i64>, kind: Kind, active: &Taps, next: &str) -> String {
    let items: String = reasons
        .iter()
        .map(|r| chip(cluster_id, *r, article_id, kind, active.contains(&(*r, article_id)), next))
        .collect();
    format!(r#"<div class="chips">{items}</div>"#)
}

fn source_reasons(s: &Story) -> Vec<Reason> {
    SOURCE_REASONS.iter().copied().filter(|r| *r != Reason::GreatWriter || s.author_name.is_some()).collect()
}

fn source_chips(cluster_id: i64, s: &Story, active: &Taps, next: &str) -> String {
    format!(
        r#"<div class="source-rate"><span class="empty">rate {}</span>{}</div>"#,
        escape(&s.source_name),
        chips(cluster_id, &source_reasons(s), Some(s.id), Kind::Explicit, active, next)
    )
}

fn dismiss_dialog(id: i64, next: &str, behaviour: &str) -> String {
    let boxes: String = DISMISS_REASONS
        .iter()
        .map(|r| format!(r#"<label class="check"><input type="checkbox" name="reason" value="{}" /> {}</label>"#, r.slug(), r.label()))
        .collect();
    format!(
        r#"<button type="button" class="btn btn-small" data-open="dismiss-{id}" aria-label="dismiss">×</button>
<dialog id="dismiss-{id}" class="dialog">
	<h2>not for me</h2>
	<form method="post" action="/story/{id}/dismiss" data-card="{behaviour}" class="dismiss-form">
		<input type="hidden" name="next" value="{next}" />
		<div class="checks">{boxes}</div>
		<div class="dialog-actions"><button type="button" class="btn btn-small" data-close>cancel</button><button type="submit" class="btn btn-small">dismiss</button></div>
	</form>
</dialog>"#,
        next = escape(next),
    )
}

pub struct Card {
    pub id: i64,
    pub title: String,
    pub lead: Option<String>,
    pub sources: String,
    pub latest_at: i64,
    pub category: Option<String>,
    pub labels: Vec<Label>,
    pub is_read: bool,
    pub saved: bool,
    pub removed: bool,
    pub updated: bool,
    pub why: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListMode {
    Ten,
    Latest,
    Archive,
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn why_html(id: i64, json: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return String::new();
    };
    let parts: String = v
        .get("parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .map(|p| {
                    format!(
                        "<tr><td>{}</td><td>{:.2}</td><td>×{:.2}</td><td>{:.3}</td></tr>",
                        escape(p.get("name").and_then(Value::as_str).unwrap_or("?")),
                        num(p, "value"),
                        num(p, "weight"),
                        num(p, "contribution"),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let penalties: String = v
        .get("penalties")
        .and_then(Value::as_array)
        .map(|ps| {
            ps.iter()
                .map(|p| {
                    format!(
                        "<tr><td colspan=\"3\">{}</td><td>−{:.2}</td></tr>",
                        escape(p.get("name").and_then(Value::as_str).unwrap_or("?")),
                        num(p, "value")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let shifted = v.get("importance_raw").and_then(Value::as_u64).zip(v.get("importance").and_then(Value::as_u64)).filter(|(a, b)| a != b);
    let boost = num(&v, "boost");
    let extra: String = [
        Some(format!("<tr><th colspan=\"3\">base</th><th>{:.3}</th></tr>", num(&v, "base"))),
        shifted.map(|(raw, adj)| format!("<tr><td colspan=\"3\">importance calibrated by your ratings</td><td>{raw} → {adj}</td></tr>")),
        Some(penalties),
        Some(format!(
            "<tr><td colspan=\"3\">recency ({:.0} h old, half-life {:.0} h)</td><td>×{:.2}</td></tr>",
            num(&v, "age_hours"),
            num(&v, "half_life_hours"),
            num(&v, "recency")
        )),
        (boost > 0.0).then(|| format!("<tr><td colspan=\"3\">updated</td><td>+{boost:.2}</td></tr>")),
        Some(format!("<tr><th colspan=\"3\">total</th><th>{:.3}</th></tr>", num(&v, "total"))),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(
        r#"<button type="button" class="btn btn-small" data-open="why-{id}">why this?</button>
<dialog id="why-{id}" class="dialog">
	<h2>why this?</h2>
	<div class="table-wrap"><table class="data-table">
		<thead><tr><th>part</th><th>value</th><th>weight</th><th>adds</th></tr></thead>
		<tbody>{parts}{extra}</tbody>
	</table></div>
	<form method="dialog" class="dialog-actions"><button class="btn btn-small">close</button></form>
</dialog>"#
    )
}

fn list_card(card: &Card, now: i64, next: &str, mode: ListMode) -> String {
    let lead = card
        .lead
        .as_deref()
        .map(|l| format!(r#"<p class="card-preview clamp-2">{}</p>"#, escape(&snippet(l, 300))))
        .unwrap_or_default();
    let state = if mode == ListMode::Archive {
        state_pills(card.is_read, card.saved, card.removed)
    } else {
        state_pills(false, false, card.removed)
    };
    let updated = if card.updated { r#"<span class="pill">updated</span>"# } else { "" };
    let chip = card
        .category
        .as_deref()
        .map(|c| format!(r#"<span class="pill chip">{}</span>"#, escape(c)))
        .unwrap_or_default();
    let read = if card.is_read {
        String::new()
    } else {
        let behaviour = match mode {
            ListMode::Ten => Some("replace"),
            ListMode::Latest => Some("remove"),
            ListMode::Archive => None,
        };
        action_form(card.id, "read", "mark read", next, behaviour)
    };
    let why = match (mode, card.why.as_deref()) {
        (ListMode::Ten, Some(json)) => why_html(card.id, json),
        _ => String::new(),
    };
    let dismiss = match mode {
        ListMode::Ten => dismiss_dialog(card.id, next, "replace"),
        ListMode::Latest => dismiss_dialog(card.id, next, "remove"),
        ListMode::Archive => String::new(),
    };
    format!(
        r#"<article class="card" data-cluster="{id}">
	<div class="card-head">
		<span class="card-source">{sources}</span>
		<span class="time">{ago}</span>
	</div>
	<h2><a href="/story/{id}">{title}</a></h2>
	{lead}
	<div class="card-foot"><div class="labels">{chip}{updated}{state}{labels}</div><div class="card-actions">{why}{read}{dismiss}</div></div>
</article>"#,
        id = card.id,
        sources = escape(&card.sources),
        ago = relative(card.latest_at, now),
        title = escape(&card.title),
        labels = labels_html(&card.labels),
    )
}

pub fn card_html(card: &Card, now: i64) -> String {
    list_card(card, now, "/", ListMode::Ten)
}

fn cards(items: &[Card], now: i64, next: &str, mode: ListMode) -> String {
    if items.is_empty() {
        r#"<div class="card"><p class="empty">there is nothing</p></div>"#.to_string()
    } else {
        items.iter().map(|i| list_card(i, now, next, mode)).collect()
    }
}

fn urgent_strip(urgent: &[Card], now: i64) -> String {
    if urgent.is_empty() {
        return String::new();
    }
    let items: String = urgent
        .iter()
        .map(|c| {
            format!(
                r#"<a class="urgent-item" href="/story/{id}"><span class="urgent-tag">urgent</span><span class="urgent-title">{title}</span><span class="time">{ago}</span></a>"#,
                id = c.id,
                title = escape(&c.title),
                ago = relative(c.latest_at, now),
            )
        })
        .collect();
    format!(r#"<section class="urgent-lane" aria-label="urgent">{items}</section>"#)
}

pub fn ten_page(items: &[Card], urgent: &[Card], warning: Option<&str>, now: i64) -> String {
    let body = format!(
        r#"{strip}<section class="page-ten">{banner}
	<h1>the ten</h1>
	<div class="cards">{cards}</div>
	<p class="empty more-link"><a href="/latest">everything, newest first</a></p>
</section>"#,
        cards = if items.is_empty() {
            r#"<div class="card"><p class="empty">nothing has been ranked yet</p></div>"#.to_string()
        } else {
            cards(items, now, "/", ListMode::Ten)
        },
        strip = urgent_strip(urgent, now),
        banner = budget_banner(warning),
    );
    layout("the ten", Screen::Ten, &body)
}

pub fn latest_page(items: &[Card], now: i64, older: Option<&str>, is_first: bool) -> String {
    let newer = if is_first {
        String::new()
    } else {
        r#"<a class="btn" href="/latest">newest</a>"#.to_string()
    };
    let older = older
        .map(|c| format!(r#"<a class="btn" href="/latest?{}">older</a>"#, escape(&query_string(&[("before", c)]))))
        .unwrap_or_default();
    let body = format!(
        r#"<section class="page-ten">
	<h1>latest</h1>
	<div class="cards">{cards}</div>
	<div class="pager">{newer}{older}</div>
</section>"#,
        cards = cards(items, now, "/latest", ListMode::Latest),
    );
    layout("latest", Screen::Latest, &body)
}

pub struct ArchiveForm<'a> {
    pub q: &'a str,
    pub status: &'a str,
    pub category: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

pub fn archive_page(
    form: &ArchiveForm<'_>,
    categories: &[(String, String)],
    items: &[Card],
    now: i64,
    older: Option<&str>,
) -> String {
    let option = |value: &str| {
        let sel = if form.status == value { " selected" } else { "" };
        format!(r#"<option value="{value}"{sel}>{value}</option>"#)
    };
    let category_options: String = std::iter::once((String::new(), "all".to_string()))
        .chain(categories.iter().cloned())
        .map(|(slug, name)| {
            let sel = if form.category == slug { " selected" } else { "" };
            format!(r#"<option value="{}"{sel}>{}</option>"#, escape(&slug), escape(&name))
        })
        .collect();
    let params = [
        ("q", form.q),
        ("status", form.status),
        ("category", form.category),
        ("from", form.from),
        ("to", form.to),
    ];
    let here = format!("/archive?{}", query_string(&params));
    let older = older
        .map(|c| {
            let mut p = params.to_vec();
            p.push(("before", c));
            format!(r#"<a class="btn" href="/archive?{}">older</a>"#, escape(&query_string(&p)))
        })
        .unwrap_or_default();
    let body = format!(
        r#"<section class="page-archive">
	<h1>archive</h1>
	<form class="archive-form" method="get" action="/archive">
		<div class="search">
			<input type="text" name="q" value="{q}" placeholder="search" aria-label="Search the archive" />
			<button type="submit" class="btn">search</button>
		</div>
		<div class="filters">
			<label>status <select name="status">{all}{read}{saved}{rejected}</select></label>
			<label>category <select name="category">{category_options}</select></label>
			<label>from <input type="date" name="from" value="{from}" /></label>
			<label>to <input type="date" name="to" value="{to}" /></label>
		</div>
	</form>
	<div class="cards">{cards}</div>
	<div class="pager">{older}</div>
</section>"#,
        q = escape(form.q),
        all = option("all"),
        read = option("read"),
        saved = option("saved"),
        rejected = option("rejected"),
        from = escape(form.from),
        to = escape(form.to),
        cards = cards(items, now, &here, ListMode::Archive),
    );
    layout("archive", Screen::Archive, &body)
}

fn paragraphs(text: &str) -> String {
    text.split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .map(|p| format!("<p>{}</p>", escape(p)))
        .collect()
}

fn notices(s: &Story, now: i64) -> String {
    let source = escape(&s.source_name);
    let removed = s
        .removed_at
        .map(|t| format!("removed by publisher {}", relative(t, now)));
    let wayback = s
        .wayback_url
        .as_deref()
        .filter(|_| s.content_origin == "wayback")
        .map(|u| {
            format!(
                r#"text recovered from the <a href="{}" target="_blank" rel="noopener noreferrer">wayback machine</a>"#,
                escape(u)
            )
        });
    let fetch = match (s.fetch_status.as_str(), s.fetch_note.as_deref()) {
        ("blocked", Some("robots")) => Some(format!("{source} asks readers not to fetch this page, so only the feed excerpt is shown")),
        ("blocked", Some("robots unavailable")) => Some(format!("{source} did not answer, so only the feed excerpt is shown for now")),
        ("blocked", _) => Some(format!("{source} blocked our fetch, so only the feed excerpt is shown")),
        ("paywalled", _) => Some(format!("paywalled: read the full story at {source}")),
        ("excerpt", Some(n)) => Some(format!("only an excerpt was available ({})", escape(n))),
        ("excerpt", None) => Some("full text not fetched yet".to_string()),
        _ => None,
    };
    let items: String = [removed, wayback, fetch]
        .into_iter()
        .flatten()
        .map(|n| format!("<p>{n}</p>"))
        .collect();
    if items.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="notice">{items}</div>"#)
    }
}

fn images_html(article_id: i64, count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    let imgs: String = (0..count)
        .map(|n| format!(r#"<img src="/img/{article_id}/{n}" alt="" loading="lazy" />"#))
        .collect();
    format!(
        r#"<details class="images"><summary>show images ({count})</summary><div class="image-list">{imgs}</div></details>"#
    )
}

fn story_flags(s: &Story) -> SourceFlags {
    flags(s.state_media, s.state_aligned, s.paywalled, s.primary_source, s.opinion_default)
}

fn byline(s: &Story) -> String {
    s.author_name
        .as_deref()
        .map(|a| format!(" · {}", escape(a)))
        .unwrap_or_default()
}

fn article_body(s: &Story) -> String {
    s.content_text
        .as_deref()
        .map(paragraphs)
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| r#"<p class="empty">the feed had no text for this story</p>"#.to_string())
}

fn other_source(s: &Story, now: i64, rate: &str) -> String {
    format!(
        r#"<details class="source">
	<summary><span class="source-name">{source}</span>{byline} · {ago}<span class="source-title">{title}</span></summary>
	<div class="labels">{labels}</div>
	{notices}
	{images}
	<div class="story-text">{body}</div>
	<p><a href="{url}" target="_blank" rel="noopener noreferrer">open at {source}</a>{english}</p>{rate}
</details>"#,
        source = escape(&s.source_name),
        byline = byline(s),
        ago = relative(s.published_at, now),
        title = escape(&s.title),
        labels = labels_html(&source_labels(story_flags(s))),
        notices = notices(s, now),
        images = images_html(s.id, parse_images(s.images_json.as_deref()).len()),
        body = article_body(s),
        url = escape(&s.url),
        english = if display(s.language.as_deref()) == Display::AsIs {
            String::new()
        } else {
            format!(r#" · <a href="/source/{}?view=en">read in english</a>"#, s.id)
        },
    )
}

pub struct LangView<'a> {
    pub toggle: Option<(&'static str, &'static str)>,
    pub lead: Option<&'a Translation>,
    pub notice: Option<&'static str>,
}

pub fn translated_body(t: &Translation) -> String {
    let body: String = t.texts.iter().skip(1).map(|p| format!("<p>{}</p>", escape(p))).collect();
    let more = if t.truncated {
        r#"<p class="empty">the translation covers the first part of the article; switch to the original for the rest</p>"#
    } else {
        ""
    };
    format!("{body}{more}")
}

pub fn toggle_link(href_base: &str, toggle: Option<(&'static str, &'static str)>) -> String {
    toggle
        .map(|(view, label)| format!(r#"<a class="btn btn-small" href="{href_base}?view={view}">{label}</a>"#))
        .unwrap_or_default()
}

pub fn story_page(
    cluster_id: i64,
    lead: &Story,
    others: &[&Story],
    combined: &Combined<'_>,
    lang: &LangView<'_>,
    active: &Taps,
    now: i64,
) -> String {
    let next = format!("/story/{cluster_id}");
    let rate = |s: &Story| source_chips(cluster_id, s, active, &next);
    let read = if lead.is_read != 0 {
        action_form(cluster_id, "unread", "mark unread", &next, None)
    } else {
        action_form(cluster_id, "read", "mark read", &next, None)
    };
    let save = if lead.saved != 0 {
        action_form(cluster_id, "unsave", "unsave", &next, None)
    } else {
        action_form(cluster_id, "save", "save", &next, None)
    };
    let types: Vec<String> = lead
        .cluster_content_types
        .as_deref()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_default();
    let lead_labels = story_labels(story_flags(lead), &types);
    let chip = lead
        .cluster_category
        .as_deref()
        .map(|c| format!(r#"<span class="pill chip">{}</span>"#, escape(c)))
        .unwrap_or_default();
    let url = escape(&lead.url);
    let removed = lead.removed_at.is_some() || others.iter().any(|s| s.removed_at.is_some());
    let all: Vec<&Story> = std::iter::once(lead).chain(others.iter().copied()).collect();
    let updated = match combined {
        Combined::Text { highlight, .. } if !highlight.is_empty() => r#"<span class="pill">updated</span>"#,
        _ => "",
    };
    let (title, meta, main, sources_html) = match combined {
        Combined::Text { headline, .. } => {
            let list: String = all.iter().map(|s| other_source(s, now, &rate(s))).collect();
            (
                escape(headline),
                format!("combined from {} sources · {}", all.len(), relative(lead.published_at, now)),
                combined_html(combined, &all),
                format!(r#"<section class="sources"><h2>the sources</h2>{list}</section>"#),
            )
        }
        Combined::Fallback | Combined::None => {
            let note = if matches!(combined, Combined::Fallback) {
                format!(
                    r#"<div class="notice"><p>these sources could not be combined reliably, so this shows the most complete report, from {}</p></div>"#,
                    escape(&lead.source_name)
                )
            } else {
                String::new()
            };
            let list: String = others.iter().map(|s| other_source(s, now, &rate(s))).collect();
            let sources_html = if others.is_empty() {
                String::new()
            } else {
                format!(r#"<section class="sources"><h2>also covered by {} more</h2>{list}</section>"#, others.len())
            };
            (
                escape(lang.lead.and_then(|t| t.texts.first()).unwrap_or(&lead.title)),
                format!("{}{} · {}", escape(&lead.source_name), byline(lead), relative(lead.published_at, now)),
                format!(
                    r#"{note}{notices}{images}<div class="story-text">{body}</div><p><a href="{url}" target="_blank" rel="noopener noreferrer">continue at {source}</a></p>{lead_rate}"#,
                    notices = notices(lead, now),
                    images = images_html(lead.id, parse_images(lead.images_json.as_deref()).len()),
                    body = lang.lead.map_or_else(|| article_body(lead), translated_body),
                    source = escape(&lead.source_name),
                    lead_rate = rate(lead),
                ),
                sources_html,
            )
        }
    };
    let body = format!(
        r#"<section class="page-story" data-dwell="/story/{cluster_id}/dwell">
	<div class="story-main">
		<p class="card-source">{meta}</p>
		<h1>{title}</h1>
		<div class="labels">{chip}{updated}{state}{labels}</div>
{lang_notice}
		{main}
		<section class="rate"><h2>how was this?</h2>{story_chips}</section>
		{sources_html}
	</div>
	<aside class="story-actions">
		{read}
		{save}
		<a class="btn btn-small" href="{url}" target="_blank" rel="noopener noreferrer">open original</a>
<a class="btn btn-small" href="/story/{cluster_id}/analysis">find analysis</a>
{toggle}
		<button type="button" class="btn btn-small" data-copy="{url}">copy link</button>
	</aside>
</section>"#,
        state = state_pills(lead.is_read != 0, lead.saved != 0, removed),
        labels = labels_html(&lead_labels),
        story_chips = chips(cluster_id, &STORY_REASONS, None, Kind::Explicit, active, &next),
        lang_notice = lang.notice.map(|n| format!(r#"<div class="notice"><p>{n}</p></div>"#)).unwrap_or_default(),
        toggle = toggle_link(&next, lang.toggle),
    );
    layout(&lead.title, Screen::Other, &body)
}

fn health_table(sources: &[SourceHealth], now: i64) -> String {
    if sources.is_empty() {
        return r#"<p class="empty">no sources yet</p>"#.to_string();
    }
    let rows: String = sources
        .iter()
        .map(|s| {
            let status = match (s.enabled, s.last_status) {
                (0, _) => "off".to_string(),
                (_, Some(code)) => code.to_string(),
                (_, None) => "never".to_string(),
            };
            let last = s
                .last_fetched_at
                .map(|t| relative(t, now))
                .unwrap_or_else(|| "—".to_string());
            let class = if s.consecutive_failures > 0 { r#" class="warn""# } else { "" };
            format!(
                "<tr{class}><td>{}</td><td>{status}</td><td>{}</td><td>{last}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape(&s.name),
                s.consecutive_failures,
                s.items_24h,
                s.extracted_24h,
                s.blocked_24h,
            )
        })
        .collect();
    format!(
        r#"<div class="table-wrap"><table class="data-table">
	<thead><tr><th>source</th><th>status</th><th>failures</th><th>last fetch</th><th>new 24 h</th><th>full text</th><th>blocked</th></tr></thead>
	<tbody>{rows}</tbody>
</table></div>"#
    )
}

pub fn settings_page(rows: &[(String, String)], sources: &[SourceHealth], ranking: &str, now: i64) -> String {
    let table = if rows.is_empty() {
        r#"<p class="empty">there is nothing</p>"#.to_string()
    } else {
        let trs: String = rows
            .iter()
            .map(|(k, v)| format!("<tr><td>{}</td><td>{}</td></tr>", escape(k), escape(v)))
            .collect();
        format!(
            r#"<div class="table-wrap"><table class="data-table">
	<thead><tr><th>key</th><th>value</th></tr></thead>
	<tbody>{trs}</tbody>
</table></div>"#
        )
    };
    let body = format!(
        r#"<section class="page-settings">
	<h1>settings</h1>
	{ranking}
	<h2>sources</h2>
	{health}
	<h2>tunables</h2>
	{table}
</section>"#,
        health = health_table(sources, now),
    );
    layout("settings", Screen::Settings, &body)
}

pub fn message_page(title: &str, lines: &[String]) -> String {
    let items: String = lines
        .iter()
        .map(|l| format!("<li>{}</li>", escape(l)))
        .collect();
    let body = format!(
        r#"<section class="page-message">
	<h1>{}</h1>
	<ul class="plain-list">{items}</ul>
</section>"#,
        escape(title)
    );
    layout(title, Screen::Other, &body)
}

pub struct CategoryView {
    pub name: String,
    pub description: String,
    pub gate: i64,
}

pub struct PipelineView {
    pub prefilter_passed: i64,
    pub prefilter_archived: i64,
    pub classified: i64,
    pub classify_invalid: i64,
}

pub fn ranking_section(categories: &[CategoryView], counts: &PipelineView) -> String {
    let rows: String = categories
        .iter()
        .map(|c| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape(&c.name),
                c.gate,
                escape(&c.description)
            )
        })
        .collect();
    format!(
        r#"<h2>ranking, last 24 h</h2>
	<p>pre-filter: {} passed, {} archived · classified: {}, invalid replies: {} · <a href="/settings/labels">labelling</a> · <a href="/settings/learning">learning</a> · <a href="/onboarding">calibrate</a></p>
	<h2>categories</h2>
	<div class="table-wrap"><table class="data-table">
		<thead><tr><th>category</th><th>gate</th><th>interest</th></tr></thead>
		<tbody>{rows}</tbody>
	</table></div>"#,
        counts.prefilter_passed, counts.prefilter_archived, counts.classified, counts.classify_invalid,
    )
}

pub struct LabelItem {
    pub id: i64,
    pub title: String,
    pub lead: Option<String>,
    pub source_name: String,
    pub category: Option<String>,
    pub importance: Option<i64>,
    pub content_type: Option<String>,
    pub labelled: bool,
}

fn select(name: &str, options: &[(String, String)], current: Option<&str>) -> String {
    let opts: String = std::iter::once((String::new(), "—".to_string()))
        .chain(options.iter().cloned())
        .map(|(value, label)| {
            let sel = if current == Some(value.as_str()) { " selected" } else { "" };
            format!(r#"<option value="{}"{sel}>{}</option>"#, escape(&value), escape(&label))
        })
        .collect();
    format!(r#"<select name="{name}">{opts}</select>"#)
}

pub fn labels_page(items: &[LabelItem], categories: &[(String, String)], content_types: &[&str]) -> String {
    let done = items.iter().filter(|i| i.labelled).count();
    let mut category_options = categories.to_vec();
    category_options.push(("none".into(), "none of these".into()));
    let importance: Vec<(String, String)> = (1..=10).map(|n| (n.to_string(), n.to_string())).collect();
    let types: Vec<(String, String)> = content_types.iter().map(|t| (t.to_string(), t.replace('_', " "))).collect();
    let rows: String = items
        .iter()
        .map(|i| {
            let class = if i.labelled { "card label-row labelled" } else { "card label-row" };
            let importance_now = i.importance.map(|n| n.to_string());
            format!(
                r#"<article class="{class}">
	<p class="card-source">{source} · #{id}</p>
	<h2>{title}</h2>
	<p class="card-preview clamp-3">{lead}</p>
	<form class="label-form" method="post" action="/settings/labels/{id}">
		<label>category {cat}</label>
		<label>importance {imp}</label>
		<label>type {typ}</label>
		<button type="submit" class="btn btn-small">save</button>
	</form>
</article>"#,
                source = escape(&i.source_name),
                id = i.id,
                title = escape(&i.title),
                lead = escape(&snippet(i.lead.as_deref().unwrap_or(""), 300)),
                cat = select("category", &category_options, i.category.as_deref()),
                imp = select("importance", &importance, importance_now.as_deref()),
                typ = select("content_type", &types, i.content_type.as_deref()),
            )
        })
        .collect();
    let body = format!(
        r#"<section class="page-settings">
	<h1>labelling</h1>
	<p>label each story as you would want the classifier to. importance is world-level, not personal: 10 = war declared on a major power; 8-9 major national or international news; 6-7 notable in its field; 4-5 routine; 1-3 trivia or promotion. each row saves when all three are set.</p>
	<p class="label-progress"><span id="labelled-count">{done}</span> of {total} labelled · <a href="/settings/labels/eval">evaluate models</a></p>
	<div class="cards">{rows}</div>
</section>"#,
        total = items.len(),
    );
    layout("labelling", Screen::Settings, &body)
}

pub struct EvalView<'a> {
    pub model: &'a str,
    pub models: &'a [&'a str],
    pub report: Option<&'a news_core::classify::EvalReport>,
    pub call_errors: &'a [String],
    pub floors: &'a [news_core::prefilter::FloorRow],
    pub misses: &'a [(String, String, String)],
}

fn pct(n: usize, d: usize) -> String {
    if d == 0 {
        "—".into()
    } else {
        format!("{:.0}%", 100.0 * n as f64 / d as f64)
    }
}

pub fn eval_page(v: &EvalView<'_>) -> String {
    let links: String = v
        .models
        .iter()
        .map(|m| {
            format!(
                r#"<a class="btn btn-small" href="/settings/labels/eval?{}">{}</a> "#,
                escape(&query_string(&[("model", m)])),
                escape(m.rsplit('/').next().unwrap_or(m))
            )
        })
        .collect();
    let report = v
        .report
        .map(|r| {
            let valid = r.total - r.invalid;
            format!(
                r#"<h2>{model}</h2>
	<div class="table-wrap"><table class="data-table"><tbody>
		<tr><td>labelled articles</td><td>{total}</td></tr>
		<tr><td>invalid replies</td><td>{invalid} ({invalid_pct})</td></tr>
		<tr><td>category correct</td><td>{cat} ({cat_pct})</td></tr>
		<tr><td>content type correct</td><td>{ct} ({ct_pct})</td></tr>
		<tr><td>importance within ±1</td><td>{w1} ({w1_pct})</td></tr>
		<tr><td>importance mean error</td><td>{mae:.2}</td></tr>
	</tbody></table></div>"#,
                model = escape(v.model),
                total = r.total,
                invalid = r.invalid,
                invalid_pct = pct(r.invalid, r.total),
                cat = r.category_correct,
                cat_pct = pct(r.category_correct, valid),
                ct = r.content_type_correct,
                ct_pct = pct(r.content_type_correct, valid),
                w1 = r.importance_within_one,
                w1_pct = pct(r.importance_within_one, valid),
                mae = r.importance_mean_abs_error,
            )
        })
        .unwrap_or_else(|| r#"<p class="empty">pick a model to run it on your labelled articles (about 20 calls)</p>"#.to_string());
    let errors = v
        .call_errors
        .first()
        .map(|first| {
            format!(
                r#"<div class="notice"><p>{} of the model calls failed. first error: {}</p></div>"#,
                v.call_errors.len(),
                escape(first)
            )
        })
        .unwrap_or_default();
    let floor_rows: String = v
        .floors
        .iter()
        .map(|f| {
            format!(
                "<tr><td>{:.3}</td><td>{} of {} ({})</td><td>{} of {} ({})</td></tr>",
                f.floor,
                f.relevant_kept,
                f.relevant_total,
                pct(f.relevant_kept, f.relevant_total),
                f.archived,
                f.total,
                pct(f.archived, f.total)
            )
        })
        .collect();
    let misses: String = v
        .misses
        .iter()
        .map(|(title, truth, got)| format!("<tr><td>{}</td><td>{}</td><td>{}</td></tr>", escape(title), escape(truth), escape(got)))
        .collect();
    let body = format!(
        r#"<section class="page-settings">
	<h1>evaluate</h1>
	<p>{links}</p>
	{errors}
	{report}
	<h2>disagreements</h2>
	<div class="table-wrap"><table class="data-table"><thead><tr><th>story</th><th>yours</th><th>model</th></tr></thead><tbody>{misses}</tbody></table></div>
	<h2>pre-filter floor</h2>
	<p>relevant = you gave it a category. archived = skipped by the classifier.</p>
	<div class="table-wrap"><table class="data-table"><thead><tr><th>floor</th><th>relevant kept</th><th>archived</th></tr></thead><tbody>{floor_rows}</tbody></table></div>
</section>"#
    );
    layout("evaluate", Screen::Settings, &body)
}

pub enum Combined<'a> {
    Text {
        headline: &'a str,
        segments: &'a [Segment],
        sources: &'a [(String, i64)],
        highlight: &'a [String],
    },
    Fallback,
    None,
}

fn source_tags(ids: &[String], sources: &[(String, i64)], articles: &[&Story]) -> String {
    ids.iter()
        .filter_map(|sid| {
            let article_id = sources.iter().find(|(s, _)| s == sid).map(|(_, a)| *a)?;
            let a = articles.iter().find(|a| a.id == article_id)?;
            let state = if a.state_media != 0 {
                " · state"
            } else if a.state_aligned != 0 {
                " · state-aligned"
            } else {
                ""
            };
            Some(format!(
                r#"<a class="source-tag" href="{}" target="_blank" rel="noopener noreferrer">{}{state}</a>"#,
                escape(&a.url),
                escape(&a.source_name)
            ))
        })
        .collect()
}

fn combined_html(c: &Combined<'_>, articles: &[&Story]) -> String {
    let Combined::Text { segments, sources, highlight, .. } = c else {
        return String::new();
    };
    let body: String = segments
        .iter()
        .map(|seg| {
            let class = if highlight.contains(&seg.id) { "segment new" } else { "segment" };
            if seg.is_conflict() {
                let claims: String = seg
                    .claims
                    .iter()
                    .map(|cl| format!("<li>{} {}</li>", escape(&cl.text), source_tags(&cl.sources, sources, articles)))
                    .collect();
                format!(r#"<div class="{class} conflict"><p class="conflict-title">sources disagree</p><ul>{claims}</ul></div>"#)
            } else {
                format!(
                    r#"<p class="{class}">{} {}</p>"#,
                    escape(seg.text.as_deref().unwrap_or("")),
                    source_tags(&seg.sources, sources, articles)
                )
            }
        })
        .collect();
    format!(r#"<div class="combined">{body}</div>"#)
}

pub fn usage_section(rows: &[crate::db::UsageRow]) -> String {
    if rows.is_empty() {
        return r#"<h2>model usage, last 7 days</h2><p class="empty">no calls recorded yet</p>"#.to_string();
    }
    let trs: String = rows
        .iter()
        .map(|r| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape(&r.day),
                escape(&r.stage),
                escape(r.model.rsplit('/').next().unwrap_or(&r.model)),
                r.calls,
                r.input_tokens,
                r.output_tokens
            )
        })
        .collect();
    format!(
        r#"<h2>model usage, last 7 days</h2>
	<div class="table-wrap"><table class="data-table">
		<thead><tr><th>day</th><th>stage</th><th>model</th><th>calls</th><th>tokens in</th><th>tokens out</th></tr></thead>
		<tbody>{trs}</tbody>
	</table></div>"#
    )
}

pub struct LearningView<'a> {
    pub weights: &'a [crate::db::WeightView],
    pub writers: &'a [crate::db::Writer],
    pub q: &'a str,
    pub explicit: i64,
    pub implicit: i64,
    pub onboarding: i64,
    pub labels_pending: usize,
    pub notice: Option<&'a str>,
}

fn weight_rows(weights: &[crate::db::WeightView]) -> String {
    if weights.is_empty() {
        return r#"<p class="empty">nothing learned yet</p>"#.to_string();
    }
    let rows: String = weights
        .iter()
        .map(|w| {
            let kind = w.entity_type.replace('_', " ");
            let name = w.name.clone().unwrap_or_else(|| w.entity_id.clone());
            format!(
                "<tr><td>{}</td><td>{}</td><td>{:+.2}</td><td>{}</td></tr>",
                escape(&kind),
                escape(&name),
                w.weight,
                w.n_obs
            )
        })
        .collect();
    format!(
        r#"<div class="table-wrap"><table class="data-table">
	<thead><tr><th>kind</th><th>what</th><th>weight</th><th>ratings</th></tr></thead>
	<tbody>{rows}</tbody>
</table></div>"#
    )
}

fn writer_button(id: i64, status: &str, label: &str, current: &str, q: &str) -> String {
    if status == current {
        return format!(r#"<button type="button" class="btn btn-small active" disabled>{label}</button>"#);
    }
    format!(
        r#"<form method="post" action="/settings/writers/{id}"><input type="hidden" name="status" value="{status}" /><input type="hidden" name="q" value="{q}" /><button type="submit" class="btn btn-small">{label}</button></form>"#,
        q = escape(q),
    )
}

fn writer_rows(writers: &[crate::db::Writer], q: &str) -> String {
    if writers.is_empty() {
        return r#"<p class="empty">no writers rated, favourited or blacklisted yet</p>"#.to_string();
    }
    let rows: String = writers
        .iter()
        .map(|w| {
            format!(
                r#"<tr><td>{name}</td><td>{articles}</td><td>{weight}</td><td><div class="card-actions">{fav}{neutral}{block}</div></td></tr>"#,
                name = escape(&w.display_name),
                articles = w.articles,
                weight = w.weight.map(|x| format!("{x:+.2}")).unwrap_or_default(),
                fav = writer_button(w.id, "favourite", "favourite", &w.status, q),
                neutral = writer_button(w.id, "neutral", "neutral", &w.status, q),
                block = writer_button(w.id, "blocked", "blacklist", &w.status, q),
            )
        })
        .collect();
    format!(
        r#"<div class="table-wrap"><table class="data-table">
	<thead><tr><th>writer</th><th>articles</th><th>weight</th><th></th></tr></thead>
	<tbody>{rows}</tbody>
</table></div>"#
    )
}

pub fn learning_page(v: &LearningView<'_>) -> String {
    let notice = v.notice.map(|n| format!(r#"<div class="notice"><p>{}</p></div>"#, escape(n))).unwrap_or_default();
    let import = if v.labels_pending > 0 {
        format!(
            r#"<form method="post" action="/settings/learning/import"><button type="submit" class="btn btn-small">import {} labels as ratings</button></form>"#,
            v.labels_pending
        )
    } else {
        String::new()
    };
    let body = format!(
        r#"<section class="page-settings">
	<h1>learning</h1>
	{notice}
	<p>{explicit} ratings, {onboarding} calibration ratings, {implicit} reading signals · <a href="/onboarding">calibrate</a></p>
	<div class="card-actions">{import}<form method="post" action="/settings/learning/reset"><button type="submit" class="btn btn-small">recompute from the log</button></form></div>
	<h2>writers</h2>
	<form class="archive-form" method="get" action="/settings/learning">
		<div class="search">
			<input type="text" name="q" value="{q}" placeholder="find a writer" aria-label="Find a writer" />
			<button type="submit" class="btn">find</button>
		</div>
	</form>
	{writers}
	<h2>learned weights</h2>
	{weights}
</section>"#,
        explicit = v.explicit,
        onboarding = v.onboarding,
        implicit = v.implicit,
        q = escape(v.q),
        writers = writer_rows(v.writers, v.q),
        weights = weight_rows(v.weights),
    );
    layout("learning", Screen::Settings, &body)
}

pub fn onboarding_page(items: &[Card], now: i64) -> String {
    let cards: String = if items.is_empty() {
        r#"<div class="card"><p class="empty">nothing left to calibrate from the past week</p></div>"#.to_string()
    } else {
        items
            .iter()
            .map(|c| {
                let lead = c
                    .lead
                    .as_deref()
                    .map(|l| format!(r#"<p class="card-preview clamp-3">{}</p>"#, escape(&snippet(l, 400))))
                    .unwrap_or_default();
                let chip = c
                    .category
                    .as_deref()
                    .map(|x| format!(r#"<span class="pill chip">{}</span>"#, escape(x)))
                    .unwrap_or_default();
                format!(
                    r#"<article class="card">
	<div class="card-head">
		<span class="card-source">{sources}</span>
		<span class="time">{ago}</span>
	</div>
	<h2><a href="/story/{id}" target="_blank" rel="noopener">{title}</a></h2>
	{lead}
	<div class="labels">{chip}{labels}</div>
	{chips}
</article>"#,
                    id = c.id,
                    sources = escape(&c.sources),
                    ago = relative(c.latest_at, now),
                    title = escape(&c.title),
                    labels = labels_html(&c.labels),
                    chips = chips(c.id, &STORY_REASONS, None, Kind::Onboarding, &[], "/onboarding"),
                )
            })
            .collect()
    };
    let body = format!(
        r#"<section class="page-ten">
	<h1>calibrate</h1>
	<p>rate as many as you like; each tap only adjusts weights, nothing is hidden or archived. tap again to undo. reload for more.</p>
	<div class="cards">{cards}</div>
</section>"#
    );
    layout("calibrate", Screen::Settings, &body)
}

pub fn source_page(cluster_id: i64, s: &Story, translated: Option<&Translation>, lang: &LangView<'_>, now: i64) -> String {
    let title = translated.and_then(|t| t.texts.first()).unwrap_or(&s.title);
    let body = format!(
        r#"<section class="page-story">
	<div class="story-main">
		<p class="card-source">{source}{byline} · {ago}</p>
		<h1>{title}</h1>
		<div class="labels">{labels}</div>
		{lang_notice}
		{notices}
		<div class="story-text">{text}</div>
		<p><a href="{url}" target="_blank" rel="noopener noreferrer">open at {source}</a></p>
	</div>
	<aside class="story-actions">
		<a class="btn btn-small" href="/story/{cluster_id}">back to the story</a>
		{toggle}
	</aside>
</section>"#,
        source = escape(&s.source_name),
        byline = byline(s),
        ago = relative(s.published_at, now),
        title = escape(title),
        labels = labels_html(&source_labels(story_flags(s))),
        lang_notice = lang.notice.map(|n| format!(r#"<div class="notice"><p>{n}</p></div>"#)).unwrap_or_default(),
        notices = notices(s, now),
        text = translated.map_or_else(|| article_body(s), translated_body),
        url = escape(&s.url),
        toggle = toggle_link(&format!("/source/{}", s.id), lang.toggle),
    );
    layout(&s.title, Screen::Other, &body)
}

pub fn analysis_page(cluster_id: i64, headline: &str, view: &crate::analysis::FindView, now: i64) -> String {
    let here = format!("/story/{cluster_id}/analysis");
    let local = if view.local.is_empty() {
        r#"<div class="card"><p class="empty">no analysis, features or opinion close to this story in the last month</p></div>"#.to_string()
    } else {
        cards(&view.local, now, &here, ListMode::Archive)
    };
    let web_items: String = view
        .web
        .iter()
        .map(|f| {
            let r = &f.result;
            let action = match (f.known, f.known_cluster) {
                (true, Some(c)) if c == cluster_id => r#"<span class="pill muted">in this story</span>"#.to_string(),
                (true, Some(c)) => format!(r#"<a class="btn btn-small" href="/story/{c}">in your archive</a>"#),
                (true, None) => r#"<span class="pill muted">being processed</span>"#.to_string(),
                (false, _) => format!(
                    r#"<form method="post" action="/story/{cluster_id}/add"><input type="hidden" name="url" value="{url}" /><input type="hidden" name="title" value="{title}" /><input type="hidden" name="summary" value="{summary}" /><input type="hidden" name="published" value="{published}" /><button type="submit" class="btn btn-small">add to this story</button></form>"#,
                    url = escape(&r.url),
                    title = escape(&r.title),
                    summary = escape(r.summary.as_deref().unwrap_or("")),
                    published = r.published_at.map(|t| t.to_string()).unwrap_or_default(),
                ),
            };
            let ago = r.published_at.map(|t| format!(" · {}", relative(t, now))).unwrap_or_default();
            let summary = r
                .summary
                .as_deref()
                .map(|s| format!(r#"<p class="card-preview clamp-2">{}</p>"#, escape(&snippet(s, 300))))
                .unwrap_or_default();
            format!(
                r#"<article class="card">
	<div class="card-head"><span class="card-source">{outlet}{ago}</span></div>
	<h2><a href="{url}" target="_blank" rel="noopener noreferrer">{title}</a></h2>
	{summary}
	<div class="card-foot"><div class="labels"></div><div class="card-actions">{action}</div></div>
</article>"#,
                outlet = escape(&r.outlet),
                url = escape(&r.url),
                title = escape(&r.title),
            )
        })
        .collect();
    let web = match (view.web.is_empty(), view.web_note) {
        (_, Some(note)) => format!(r#"<div class="card"><p class="empty">{note}</p></div>"#),
        (true, None) => r#"<div class="card"><p class="empty">the web search found nothing for this story</p></div>"#.to_string(),
        (false, None) => web_items,
    };
    let body = format!(
        r#"<section class="page-ten">
	<p class="card-source"><a href="/story/{cluster_id}">back to the story</a></p>
	<h1>analysis: {headline}</h1>
	<h2>from your archive</h2>
	<div class="cards">{local}</div>
	<h2>on the web</h2>
	<p class="empty">searched for: {query} · added articles are fetched and folded into the summary within the next refresh</p>
	<div class="cards">{web}</div>
</section>"#,
        headline = escape(headline),
        query = escape(&view.query),
    );
    layout("find analysis", Screen::Other, &body)
}

pub fn alerts_section(public_key: Option<&str>, subscribed: usize, recent: &[(String, crate::db::AlertLog)], now: i64) -> String {
    let controls = match public_key {
        Some(key) => format!(
            r#"<div class="push-controls" data-push-key="{key}" hidden>
	<button type="button" class="btn btn-small" data-push="on">turn on alerts on this phone</button>
	<button type="button" class="btn btn-small" data-push="off" hidden>turn off alerts on this phone</button>
</div>
<form method="post" action="/settings/alerts/test"><button type="submit" class="btn btn-small">send a test alert</button></form>"#,
            key = escape(key),
        ),
        None => r#"<p class="empty">alerts are off until the VAPID_PRIVATE_KEY secret is set</p>"#.to_string(),
    };
    let rows: String = recent
        .iter()
        .map(|(headline, a)| {
            let outcome = match (a.confirmed != 0, a.sent_at) {
                (true, Some(_)) => format!("sent to {} phones", a.delivered),
                (true, None) => "confirmed, not sent".to_string(),
                (false, _) => "second check said no".to_string(),
            };
            format!(
                r#"<tr><td><a href="/story/{id}">{headline}</a></td><td>{ago}</td><td>{outcome}</td></tr>"#,
                id = a.cluster_id,
                headline = escape(headline),
                ago = relative(a.checked_at, now),
            )
        })
        .collect();
    let table = if recent.is_empty() {
        r#"<p class="empty">no story has met the alert rule yet</p>"#.to_string()
    } else {
        format!(
            r#"<div class="table-wrap"><table class="data-table"><thead><tr><th>story</th><th>checked</th><th>outcome</th></tr></thead><tbody>{rows}</tbody></table></div>"#
        )
    };
    format!(
        r#"<h2 id="alerts">alerts</h2>
<p>importance 10, five major outlets within two hours, and a second model check; at most one a day. {subscribed} phones subscribed.</p>
<div class="card-actions">{controls}</div>
{table}"#
    )
}

pub fn budget_banner(warning: Option<&str>) -> String {
    warning
        .map(|w| format!(r#"<div class="notice budget-warning"><p>{} · <a href="/settings#costs">costs</a></p></div>"#, escape(w)))
        .unwrap_or_default()
}

pub fn cost_section(r: &crate::budget::Report) -> String {
    let days: String = r
        .days
        .iter()
        .take(8)
        .map(|d| {
            let unpriced = if d.unpriced.is_empty() {
                String::new()
            } else {
                format!(r#" <span class="empty">(no price for {})</span>"#, escape(&d.unpriced.join(", ")))
            };
            format!("<tr><td>{}</td><td>${:.3}</td><td>${:.3}</td><td>${:.3}{unpriced}</td></tr>", escape(&d.day), d.gross, d.free, d.total)
        })
        .collect();
    let prices: String = r
        .prices
        .iter()
        .map(|(model, p)| format!("<tr><td>{}</td><td>${:.3}</td><td>${:.3}</td></tr>", escape(model), p.input, p.output))
        .collect();
    let projected = match r.projected {
        Some(p) => format!("projected month ${p:.2} including the plan"),
        None => format!("projected month: not enough data yet, needs {} complete days", r.min_days),
    };
    format!(
        r#"<h2 id="costs">costs</h2>
{banner}
<p>model spend this month ${month:.2} · summaries, translations and alert checks ${strong:.2} of ${strong_budget:.2}{paused} · {projected}, budget ${budget:.2}</p>
<div class="table-wrap"><table class="data-table"><thead><tr><th>day (utc)</th><th>usage</th><th>free allowance</th><th>billed</th></tr></thead><tbody>{days}</tbody></table></div>
<p class="empty">prices per million tokens, from the model_prices setting; check them against the Cloudflare and Google pricing pages</p>
<div class="table-wrap"><table class="data-table"><thead><tr><th>model</th><th>input</th><th>output</th></tr></thead><tbody>{prices}</tbody></table></div>"#,
        banner = budget_banner(r.warning().as_deref()),
        month = r.month_total,
        strong = r.strong_spent,
        strong_budget = r.strong_budget,
        paused = if r.paused { " (paused)" } else { "" },
        budget = r.budget_monthly,
    )
}
