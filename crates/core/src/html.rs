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

#[cfg(test)]
mod tests {
    use super::*;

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
