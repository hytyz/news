use chrono::NaiveDate;

const MAX_TERMS: usize = 10;

pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .take(MAX_TERMS)
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

pub fn day_start(date: &str) -> Option<i64> {
    NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc().timestamp())
}

pub fn day_end(date: &str) -> Option<i64> {
    day_start(date).map(|t| t + 86_399)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_query_table() {
        let cases = [
            ("", None),
            ("   ", None),
            ("\"*-()", None),
            ("iran", Some("\"iran\"*")),
            ("  Rust   wasm ", Some("\"Rust\"* \"wasm\"*")),
            ("c++ \"quoted\" -not", Some("\"c\"* \"quoted\"* \"not\"*")),
            ("NEAR(a b)", Some("\"NEAR\"* \"a\"* \"b\"*")),
            ("россия китай", Some("\"россия\"* \"китай\"*")),
            ("中国", Some("\"中国\"*")),
            ("bc-hydro", Some("\"bc\"* \"hydro\"*")),
            (
                "a b c d e f g h i j k l",
                Some("\"a\"* \"b\"* \"c\"* \"d\"* \"e\"* \"f\"* \"g\"* \"h\"* \"i\"* \"j\"*"),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(fts_query(input).as_deref(), expected, "input: {input:?}");
        }
    }

    #[test]
    fn day_bounds_table() {
        let cases = [
            ("2027-01-15", Some(1_800_000_000 - 8 * 3600), Some(1_800_000_000 - 8 * 3600 + 86_399)),
            (" 2027-01-15 ", Some(1_799_971_200), Some(1_800_057_599)),
            ("", None, None),
            ("2027-13-01", None, None),
            ("15/01/2027", None, None),
            ("2027-02-30", None, None),
        ];
        for (input, start, end) in cases {
            assert_eq!(day_start(input), start, "start {input:?}");
            assert_eq!(day_end(input), end, "end {input:?}");
        }
    }
}
