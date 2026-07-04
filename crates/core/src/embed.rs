pub fn input(title: &str, text: Option<&str>, max_chars: usize) -> String {
    let title = title.trim();
    let body: String = text.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let budget = max_chars.saturating_sub(title.chars().count() + 2);
    if body.is_empty() || budget == 0 {
        return title.to_string();
    }
    let cut: String = body.chars().take(budget).collect();
    let cut = if body.chars().count() > budget {
        cut.rfind(' ').map_or(cut.as_str(), |i| &cut[..i]).to_string()
    } else {
        cut
    };
    format!("{title}\n\n{cut}")
}

pub fn normalize(v: &[f32]) -> Option<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (norm.is_finite() && norm > 0.0).then(|| v.iter().map(|x| x / norm).collect())
}

pub fn encode(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn decode(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

const I8_TAG: u8 = 1;

pub fn encode_i8(v: &[f32]) -> Vec<u8> {
    let max = v.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    let scale = if max > 0.0 { max / 127.0 } else { 1.0 };
    let mut out = Vec::with_capacity(5 + v.len());
    out.push(I8_TAG);
    out.extend_from_slice(&scale.to_le_bytes());
    out.extend(v.iter().map(|x| ((x / scale).round().clamp(-127.0, 127.0) as i8) as u8));
    out
}

pub fn decode_i8(bytes: &[u8]) -> Option<Vec<f32>> {
    match bytes {
        [I8_TAG, s0, s1, s2, s3, rest @ ..] if !rest.is_empty() => {
            let scale = f32::from_le_bytes([*s0, *s1, *s2, *s3]);
            scale.is_finite().then(|| rest.iter().map(|b| f32::from(*b as i8) * scale).collect())
        }
        _ => None,
    }
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn ready(content_origin: &str, fetch_note: Option<&str>, fetched_at: i64, now: i64, wait_secs: i64) -> bool {
    content_origin != "feed" || fetch_note.is_some() || now - fetched_at >= wait_secs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_table() {
        let cases = [
            ("Title", None, 100, "Title"),
            ("Title", Some(""), 100, "Title"),
            ("  Title ", Some("one  two\n\nthree"), 100, "Title\n\none two three"),
            ("Title", Some("alpha beta gamma delta"), 20, "Title\n\nalpha beta"),
            ("Title", Some("alpha beta"), 5, "Title"),
            ("Заголовок", Some("один два три"), 30, "Заголовок\n\nодин два три"),
        ];
        for (title, text, max, expected) in cases {
            assert_eq!(input(title, text, max), expected, "{title:?} {text:?} {max}");
        }
    }

    #[test]
    fn normalize_table() {
        let n = normalize(&[3.0, 4.0]).expect("normalizes");
        assert!((n[0] - 0.6).abs() < 1e-6 && (n[1] - 0.8).abs() < 1e-6);
        assert!((dot(&n, &n) - 1.0).abs() < 1e-6);
        assert_eq!(normalize(&[0.0, 0.0]), None);
        assert_eq!(normalize(&[]), None);
        assert_eq!(normalize(&[f32::NAN, 1.0]), None);
    }

    #[test]
    fn encode_round_trip() {
        let v = vec![0.5_f32, -1.25, 0.0, 3.0e-7];
        let bytes = encode(&v);
        assert_eq!(bytes.len(), 16);
        assert_eq!(decode(&bytes), Some(v));
        assert_eq!(decode(&[]), None);
        assert_eq!(decode(&[1, 2, 3]), None);
    }

    #[test]
    fn i8_round_trip() {
        let v = normalize(&[0.3, -0.1, 0.05, 0.9, -0.2]).expect("normalizes");
        let bytes = encode_i8(&v);
        assert_eq!(bytes.len(), 5 + v.len());
        let back = decode_i8(&bytes).expect("decodes");
        assert_eq!(back.len(), v.len());
        assert!((dot(&v, &back) - dot(&v, &v)).abs() < 0.002);
        let max_err = v.iter().zip(&back).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(max_err <= 0.9 / 127.0, "max error {max_err}");
    }

    #[test]
    fn i8_edge_cases() {
        assert_eq!(decode_i8(&encode_i8(&[0.0, 0.0])), Some(vec![0.0, 0.0]));
        assert_eq!(decode_i8(&[]), None);
        assert_eq!(decode_i8(&[1, 0, 0, 128, 63]), None);
        assert_eq!(decode_i8(&encode(&[0.5, 0.25])), None);
        assert!(!encode_i8(&[0.1; 1024]).len().is_multiple_of(4));
    }

    #[test]
    fn dot_table() {
        assert_eq!(dot(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
        assert_eq!(dot(&[1.0, 2.0], &[3.0, 4.0]), 11.0);
        assert_eq!(dot(&[], &[]), 0.0);
    }

    #[test]
    fn ready_table() {
        let now = 1_800_000_000;
        let wait = 7200;
        let cases = [
            ("extracted", None, now, true),
            ("wayback", None, now, true),
            ("feed", Some("full text in feed"), now, true),
            ("feed", Some("http 403"), now, true),
            ("feed", None, now, false),
            ("feed", None, now - wait + 1, false),
            ("feed", None, now - wait, true),
        ];
        for (origin, note, fetched, expected) in cases {
            assert_eq!(ready(origin, note, fetched, now, wait), expected, "{origin} {note:?} {fetched}");
        }
    }
}
