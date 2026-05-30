#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    allow: bool,
    pattern: String,
}

#[derive(Debug, Default)]
struct Group {
    agents: Vec<String>,
    rules: Vec<Rule>,
}

fn parse(text: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut last_was_agent = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        match key.as_str() {
            "user-agent" => {
                if !last_was_agent || groups.is_empty() {
                    groups.push(Group::default());
                }
                if let Some(g) = groups.last_mut() {
                    g.agents.push(value.to_ascii_lowercase());
                }
                last_was_agent = true;
            }
            "allow" | "disallow" => {
                last_was_agent = false;
                if value.is_empty() {
                    continue;
                }
                if let Some(g) = groups.last_mut() {
                    g.rules.push(Rule { allow: key == "allow", pattern: value.to_string() });
                }
            }
            _ => last_was_agent = false,
        }
    }
    groups
}

fn matches(pattern: &str, path: &str) -> bool {
    let (pattern, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let parts: Vec<&str> = pattern.split('*').collect();
    let Some((first, rest)) = parts.split_first() else {
        return true;
    };
    let Some(mut remaining) = path.strip_prefix(first) else {
        return false;
    };
    for (i, part) in rest.iter().enumerate() {
        let is_last = i == rest.len() - 1;
        if is_last && anchored {
            return remaining.ends_with(part);
        }
        match remaining.find(part) {
            Some(pos) => remaining = &remaining[pos + part.len()..],
            None => return false,
        }
    }
    !anchored || remaining.is_empty()
}

pub fn allowed(robots_txt: &str, agent: &str, path: &str) -> bool {
    let agent = agent.to_ascii_lowercase();
    let groups = parse(robots_txt);
    let ours: Vec<&Group> = groups.iter().filter(|g| g.agents.contains(&agent)).collect();
    let chosen = if ours.is_empty() {
        groups.iter().filter(|g| g.agents.iter().any(|a| a == "*")).collect()
    } else {
        ours
    };
    chosen
        .iter()
        .flat_map(|g| g.rules.iter())
        .filter(|r| matches(&r.pattern, path))
        .max_by_key(|r| (r.pattern.len(), r.allow))
        .is_none_or(|r| r.allow)
}

pub fn from_response(status: Option<u16>, body: &str) -> Option<String> {
    match status? {
        200..=299 => Some(body.to_string()),
        400..=499 => Some(String::new()),
        _ => None,
    }
}

pub fn agent_token(user_agent: &str) -> &str {
    user_agent.split('/').next().unwrap_or(user_agent).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROBOTS: &str = "
# comment
User-agent: *
Disallow: /private/
Allow: /private/public-page
Disallow: /*.pdf$
Disallow: /search?

User-agent: news-reader
User-agent: OtherBot
Disallow: /no-readers/
Allow: /

User-agent: GPTBot
Disallow: /
";

    #[test]
    fn our_group_wins_over_star() {
        let cases = [
            ("/no-readers/x", false),
            ("/private/x", true),
            ("/anything", true),
            ("/doc.pdf", true),
        ];
        for (path, expected) in cases {
            assert_eq!(allowed(ROBOTS, "news-reader", path), expected, "path {path}");
        }
    }

    #[test]
    fn star_group_for_others() {
        let cases = [
            ("/", true),
            ("/news/story", true),
            ("/private/x", false),
            ("/private/public-page", true),
            ("/private/public-page-2", true),
            ("/files/doc.pdf", false),
            ("/files/doc.pdf?x=1", true),
            ("/search?q=x", false),
            ("/search", true),
            ("/no-readers/x", true),
        ];
        for (path, expected) in cases {
            assert_eq!(allowed(ROBOTS, "somebot", path), expected, "path {path}");
        }
    }

    #[test]
    fn edge_cases() {
        assert!(allowed("", "news-reader", "/x"));
        assert!(allowed("garbage without colons", "news-reader", "/x"));
        assert!(allowed("User-agent: *\nDisallow:", "news-reader", "/x"));
        assert!(!allowed("User-agent: *\nDisallow: /", "news-reader", "/x"));
        assert!(!allowed("USER-AGENT: News-Reader\nDISALLOW: /", "news-reader", "/x"));
        assert!(allowed("User-agent: *\nDisallow: /a\nAllow: /a", "news-reader", "/a"));
        assert!(allowed("User-agent: GPTBot\nDisallow: /", "news-reader", "/x"));
    }

    #[test]
    fn matches_table() {
        let cases = [
            ("/a", "/a", true),
            ("/a", "/abc", true),
            ("/a", "/b", false),
            ("/a$", "/a", true),
            ("/a$", "/ab", false),
            ("/*.pdf$", "/x/y.pdf", true),
            ("/*.pdf$", "/x/y.pdf?z", false),
            ("/a*b*c", "/a-x-b-y-c", true),
            ("/a*b*c", "/a-x-c", false),
            ("*", "/anything", true),
        ];
        for (pattern, path, expected) in cases {
            assert_eq!(matches(pattern, path), expected, "{pattern} vs {path}");
        }
    }

    #[test]
    fn from_response_table() {
        let cases = [
            (Some(200), "User-agent: *", Some("User-agent: *")),
            (Some(404), "not found page", Some("")),
            (Some(403), "", Some("")),
            (Some(500), "", None),
            (Some(503), "", None),
            (Some(301), "", None),
            (None, "", None),
        ];
        for (status, body, expected) in cases {
            assert_eq!(from_response(status, body).as_deref(), expected, "{status:?}");
        }
    }

    #[test]
    fn agent_token_table() {
        assert_eq!(agent_token("news-reader/0.1 (+https://news.ytyz.ca)"), "news-reader");
        assert_eq!(agent_token("plain"), "plain");
    }
}
