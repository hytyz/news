use crate::url::url_hash;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageReject {
    NotAnImage,
    Svg,
    TooLarge,
}

impl std::fmt::Display for ImageReject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageReject::NotAnImage => write!(f, "not an image"),
            ImageReject::Svg => write!(f, "svg not served"),
            ImageReject::TooLarge => write!(f, "image too large"),
        }
    }
}

impl std::error::Error for ImageReject {}

pub fn r2_key(url: &str) -> String {
    format!("img/{}", url_hash(url))
}

pub fn pick(images: &[String], index: usize) -> Option<&str> {
    images.get(index).map(String::as_str)
}

pub fn merge(existing: &[String], found: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for u in existing.iter().chain(found) {
        if out.len() < max && !out.contains(u) {
            out.push(u.clone());
        }
    }
    out
}

pub fn accept(content_type: Option<&str>, len: usize, max: usize) -> Result<String, ImageReject> {
    let mime = content_type
        .and_then(|t| t.split(';').next())
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| t.starts_with("image/"))
        .ok_or(ImageReject::NotAnImage)?;
    if mime.starts_with("image/svg") {
        return Err(ImageReject::Svg);
    }
    if len > max {
        return Err(ImageReject::TooLarge);
    }
    Ok(mime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r2_key_is_stable() {
        assert_eq!(r2_key("https://a.example/x.jpg"), r2_key("https://a.example/x.jpg"));
        assert_ne!(r2_key("https://a.example/x.jpg"), r2_key("https://a.example/y.jpg"));
        assert!(r2_key("https://a.example/x.jpg").starts_with("img/"));
        assert_eq!(r2_key("").len(), 4 + 64);
    }

    #[test]
    fn pick_table() {
        let imgs = vec!["a".to_string(), "b".to_string()];
        assert_eq!(pick(&imgs, 0), Some("a"));
        assert_eq!(pick(&imgs, 1), Some("b"));
        assert_eq!(pick(&imgs, 2), None);
        assert_eq!(pick(&[], 0), None);
    }

    #[test]
    fn merge_table() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(merge(&s(&["a"]), &s(&["b", "a", "c"]), 5), s(&["a", "b", "c"]));
        assert_eq!(merge(&s(&[]), &s(&["a", "b"]), 1), s(&["a"]));
        assert_eq!(merge(&s(&["a", "b"]), &s(&[]), 5), s(&["a", "b"]));
        assert!(merge(&[], &[], 5).is_empty());
    }

    #[test]
    fn accept_table() {
        use ImageReject::*;
        let max = 1000;
        let cases = [
            (Some("image/jpeg"), 10, Ok("image/jpeg")),
            (Some("IMAGE/PNG; charset=binary"), 10, Ok("image/png")),
            (Some("image/webp"), 1000, Ok("image/webp")),
            (Some("image/webp"), 1001, Err(TooLarge)),
            (Some("image/svg+xml"), 10, Err(Svg)),
            (Some("text/html"), 10, Err(NotAnImage)),
            (Some(""), 10, Err(NotAnImage)),
            (None, 10, Err(NotAnImage)),
        ];
        for (ct, len, expected) in cases {
            assert_eq!(
                accept(ct, len, max),
                expected.map(String::from),
                "content-type {ct:?} len {len}"
            );
        }
    }
}
