pub fn escape(input: &str) -> String {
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

pub fn query_string(params: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params.iter().filter(|(_, v)| !v.is_empty()))
        .finish()
}

pub fn same_site_post(origin: Option<&str>, fetch_site: Option<&str>, own_origin: &str) -> bool {
    match (origin, fetch_site) {
        (Some(o), _) => o.eq_ignore_ascii_case(own_origin),
        (None, Some(site)) => matches!(site, "same-origin" | "none"),
        (None, None) => true,
    }
}

pub fn local_path(next: &str) -> &str {
    let ok = next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(char::is_control);
    if ok {
        next
    } else {
        "/"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_string_table() {
        let cases: [(&[(&str, &str)], &str); 5] = [
            (&[], ""),
            (&[("q", "")], ""),
            (&[("q", "iran war")], "q=iran+war"),
            (&[("q", "a&b=c"), ("status", "all")], "q=a%26b%3Dc&status=all"),
            (&[("q", ""), ("before", "1.2")], "before=1.2"),
        ];
        for (params, expected) in cases {
            assert_eq!(query_string(params), expected, "params: {params:?}");
        }
    }

    #[test]
    fn same_site_post_table() {
        let own = "https://news.ytyz.ca";
        let cases = [
            (Some("https://news.ytyz.ca"), Some("same-origin"), true),
            (Some("https://news.ytyz.ca"), None, true),
            (Some("https://NEWS.ytyz.ca"), None, true),
            (Some("https://evil.example"), Some("cross-site"), false),
            (Some("https://evil.example"), Some("same-origin"), false),
            (Some("null"), None, false),
            (Some("http://news.ytyz.ca"), None, false),
            (None, Some("same-origin"), true),
            (None, Some("none"), true),
            (None, Some("same-site"), false),
            (None, Some("cross-site"), false),
            (None, None, true),
        ];
        for (origin, site, expected) in cases {
            assert_eq!(same_site_post(origin, site, own), expected, "{origin:?} {site:?}");
        }
    }

    #[test]
    fn local_path_table() {
        let cases = [
            ("/", "/"),
            ("/story/5", "/story/5"),
            ("/archive?q=x&status=read", "/archive?q=x&status=read"),
            ("", "/"),
            ("story/5", "/"),
            ("//evil.example", "/"),
            ("/\\evil.example", "/"),
            ("https://evil.example", "/"),
            ("/a\nb", "/"),
        ];
        for (input, expected) in cases {
            assert_eq!(local_path(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn escape_table() {
        let cases = [
            ("", ""),
            ("plain text", "plain text"),
            ("a & b", "a &amp; b"),
            ("<script>", "&lt;script&gt;"),
            (r#"say "hi""#, "say &quot;hi&quot;"),
            ("it's", "it&#39;s"),
            ("&amp;", "&amp;amp;"),
            ("Россия & 中国", "Россия &amp; 中国"),
        ];
        for (input, expected) in cases {
            assert_eq!(escape(input), expected, "input: {input:?}");
        }
    }
}
