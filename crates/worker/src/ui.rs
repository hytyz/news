use news_core::extract::snippet;
use news_core::labels::{source_labels, Label, SourceFlags};
use news_core::timefmt::relative;

use serde_json::Value;

use crate::db::SourceHealth;

fn escape(input: &str) -> String {
    input
        .chars()
        .fold(String::with_capacity(input.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                other => out.push(other),
            }
            out
        })
}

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
    let updated = if card.updated { r#"<span class="pill">updated</span>"# } else { "" };
    let chip = card
        .category
        .as_deref()
        .map(|c| format!(r#"<span class="pill chip">{}</span>"#, escape(c)))
        .unwrap_or_default();
    format!(
        r#"<article class="card" data-cluster="{id}">
	<div class="card-head">
		<span class="card-source">{sources}</span>
		<span class="time">{ago}</span>
	</div>
	<h2><a href="/story/{id}">{title}</a></h2>
	{lead}
	<div class="card-foot"><div class="labels">{chip}{updated}{labels}</div></div>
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
        .map(|c| format!(r#"<a class="btn" href="/latest?before={}">older</a>"#, escape(c)))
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
