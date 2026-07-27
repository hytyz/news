use news_core::extract::snippet;
use news_core::html::{escape, query_string};
use news_core::labels::{source_labels, story_labels, Label, SourceFlags};
use news_core::timefmt::relative;

use serde_json::Value;

use crate::db::{parse_images, SourceHealth, Story};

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
    format!(
        r#"<article class="card" data-cluster="{id}">
	<div class="card-head">
		<span class="card-source">{sources}</span>
		<span class="time">{ago}</span>
	</div>
	<h2><a href="/story/{id}">{title}</a></h2>
	{lead}
	<div class="card-foot"><div class="labels">{chip}{updated}{state}{labels}</div><div class="card-actions">{read}</div></div>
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
	<p><a href="{url}" target="_blank" rel="noopener noreferrer">open at {source}</a></p>{rate}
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
    )
}

pub fn story_page(
    cluster_id: i64,
    lead: &Story,
    others: &[&Story],
    now: i64,
) -> String {
    let next = format!("/story/{cluster_id}");
    let rate = |_: &Story| String::new();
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
    let list: String = others.iter().map(|s| other_source(s, now, &rate(s))).collect();
    let sources_html = if others.is_empty() {
        String::new()
    } else {
        format!(r#"<section class="sources"><h2>also covered by {} more</h2>{list}</section>"#, others.len())
    };
    let (title, meta) = (
        escape(&lead.title),
        format!("{}{} · {}", escape(&lead.source_name), byline(lead), relative(lead.published_at, now)),
    );
    let main = format!(
        r#"{notices}{images}<div class="story-text">{body}</div><p><a href="{url}" target="_blank" rel="noopener noreferrer">continue at {source}</a></p>{lead_rate}"#,
        notices = notices(lead, now),
        images = images_html(lead.id, parse_images(lead.images_json.as_deref()).len()),
        body = article_body(lead),
        source = escape(&lead.source_name),
        lead_rate = rate(lead),
    );
    let body = format!(
        r#"<section class="page-story">
	<div class="story-main">
		<p class="card-source">{meta}</p>
		<h1>{title}</h1>
		<div class="labels">{chip}{state}{labels}</div>
		{main}
		{sources_html}
	</div>
	<aside class="story-actions">
		{read}
		{save}
		<a class="btn btn-small" href="{url}" target="_blank" rel="noopener noreferrer">open original</a>
		<button type="button" class="btn btn-small" data-copy="{url}">copy link</button>
	</aside>
</section>"#,
        state = state_pills(lead.is_read != 0, lead.saved != 0, removed),
        labels = labels_html(&lead_labels),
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
