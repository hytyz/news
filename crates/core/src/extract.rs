use lol_html::html_content::ContentType;
use lol_html::{doc_comments, element, rewrite_str, RewriteStrSettings};

const DROP: &str = "script, style, noscript, template, iframe, svg, form, nav, aside";

const BLOCKS: &str = "p, div, br, li, h1, h2, h3, h4, h5, h6, blockquote, pre, tr, figure, figcaption, section, article, header, footer, hr";

pub fn html_to_text(html: &str) -> String {
    let stripped = rewrite_str(
        html,
        RewriteStrSettings::new()
            .append_element_content_handler(element!(DROP, |el| {
                el.remove();
                Ok(())
            }))
            .append_element_content_handler(element!(BLOCKS, |el| {
                el.before("\n\n", ContentType::Text);
                if el.can_have_content() {
                    el.append("\n\n", ContentType::Text);
                }
                el.remove_and_keep_content();
                Ok(())
            }))
            .append_element_content_handler(element!("*", |el| {
                if !el.removed() {
                    el.remove_and_keep_content();
                }
                Ok(())
            }))
            .append_document_content_handler(doc_comments!(|c| {
                c.remove();
                Ok(())
            })),
    )
    .unwrap_or_else(|_| html.to_string());

    let decoded = html_escape::decode_html_entities(&stripped);
    normalise_whitespace(&decoded)
}

fn normalise_whitespace(text: &str) -> String {
    text.split("\n\n")
        .map(|para| para.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|para| !para.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn snippet(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let cut: String = flat.chars().take(max_chars).collect();
    let trimmed = match cut.rfind(' ') {
        Some(i) if i > max_chars / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", trimmed.trim_end_matches([',', '.', ';', ':', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_text_table() {
        let cases = [
            ("", ""),
            ("plain text", "plain text"),
            ("AT&T", "AT&T"),
            ("Tom &amp; Jerry", "Tom & Jerry"),
            ("it&#8217;s &quot;fine&quot;", "it\u{2019}s \"fine\""),
            ("<p>One.</p><p>Two.</p>", "One.\n\nTwo."),
            ("<p>  lots \n of   space </p>", "lots of space"),
            ("<b>bold</b> and <a href='x'>link</a>", "bold and link"),
            ("line<br>break", "line\n\nbreak"),
            ("<p>keep</p><script>evil()</script>", "keep"),
            ("<style>p{}</style><p>keep</p>", "keep"),
            ("<!-- hidden --><p>shown</p>", "shown"),
            ("<ul><li>a</li><li>b</li></ul>", "a\n\nb"),
            ("<p>Россия &mdash; 中国</p>", "Россия — 中国"),
            ("&lt;script&gt; is escaped text", "<script> is escaped text"),
        ];
        for (input, expected) in cases {
            assert_eq!(html_to_text(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn snippet_table() {
        let cases = [
            ("", 10, ""),
            ("short", 10, "short"),
            ("exactly10!", 10, "exactly10!"),
            ("one two three four five", 12, "one two…"),
            ("para one.\n\npara two", 100, "para one. para two"),
            ("averyveryverylongword", 5, "avery…"),
            ("Россия и Китай", 8, "Россия…"),
        ];
        for (input, max, expected) in cases {
            assert_eq!(snippet(input, max), expected, "input: {input:?} max {max}");
        }
    }
}
