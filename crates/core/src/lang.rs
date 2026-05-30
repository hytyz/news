use whatlang::Lang;

const MIN_CHARS: usize = 40;

fn iso639_1(lang: Lang) -> &'static str {
    match lang {
        Lang::Eng => "en",
        Lang::Rus => "ru",
        Lang::Ukr => "uk",
        Lang::Cmn => "zh",
        Lang::Jpn => "ja",
        Lang::Kor => "ko",
        Lang::Deu => "de",
        Lang::Fra => "fr",
        Lang::Spa => "es",
        Lang::Ita => "it",
        Lang::Por => "pt",
        Lang::Nld => "nl",
        Lang::Pol => "pl",
        Lang::Tur => "tr",
        Lang::Ara => "ar",
        Lang::Heb => "he",
        Lang::Pes => "fa",
        Lang::Bel => "be",
        Lang::Hin => "hi",
        other => other.code(),
    }
}

pub fn detect(text: &str, fallback: Option<&str>) -> Option<String> {
    let detected = (text.chars().count() >= MIN_CHARS)
        .then(|| whatlang::detect(text))
        .flatten()
        .filter(|info| info.is_reliable())
        .map(|info| iso639_1(info.lang()).to_string());
    detected.or_else(|| fallback.map(str::to_string))
}

pub fn detect_article(title: &str, text: &str, fallback: Option<&str>) -> Option<String> {
    detect(&format!("{title}

{text}"), fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_article_uses_title_when_text_is_short() {
        let title = "Центральный банк снова повысил процентные ставки из-за инфляции";
        assert_eq!(detect_article(title, "", Some("en")).as_deref(), Some("ru"));
        assert_eq!(detect_article("", "", Some("en")).as_deref(), Some("en"));
        assert_eq!(detect_article("Hi", "", None), None);
    }

    #[test]
    fn detect_table() {
        let cases = [
            (
                "The central bank raised interest rates again on Wednesday, citing persistent inflation.",
                None,
                Some("en"),
            ),
            (
                "Центральный банк в среду снова повысил процентные ставки, сославшись на устойчивую инфляцию.",
                Some("en"),
                Some("ru"),
            ),
            (
                "中国人民银行周三再次上调利率，理由是通货膨胀持续存在，经济增长放缓的风险正在增加。",
                None,
                Some("zh"),
            ),
            (
                "La banque centrale a de nouveau relevé ses taux d'intérêt mercredi, invoquant une inflation persistante.",
                None,
                Some("fr"),
            ),
            ("short", Some("ru"), Some("ru")),
            ("short", None, None),
            ("", Some("en"), Some("en")),
        ];
        for (text, fallback, expected) in cases {
            assert_eq!(detect(text, fallback).as_deref(), expected, "text: {text:?}");
        }
    }
}
