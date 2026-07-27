#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceFlags {
    pub state_media: bool,
    pub state_aligned: bool,
    pub paywalled: bool,
    pub primary_source: bool,
    pub opinion_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    StateMedia,
    StateAligned,
    Opinion,
    Datamined,
    Preprint,
    Primary,
    Paywalled,
}

impl Label {
    pub fn text(self) -> &'static str {
        match self {
            Label::StateMedia => "state media",
            Label::StateAligned => "state-aligned",
            Label::Opinion => "opinion",
            Label::Datamined => "datamined",
            Label::Preprint => "preprint",
            Label::Primary => "primary source",
            Label::Paywalled => "paywalled",
        }
    }

    pub fn is_caution(self) -> bool {
        !matches!(self, Label::Primary)
    }
}

pub fn source_labels(f: SourceFlags) -> Vec<Label> {
    let state = if f.state_media {
        Some(Label::StateMedia)
    } else if f.state_aligned {
        Some(Label::StateAligned)
    } else {
        None
    };
    [
        state,
        f.opinion_default.then_some(Label::Opinion),
        f.primary_source.then_some(Label::Primary),
        f.paywalled.then_some(Label::Paywalled),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn story_labels(f: SourceFlags, content_types: &[String]) -> Vec<Label> {
    let has = |t: &str| content_types.iter().any(|c| c == t);
    let all_opinion = !content_types.is_empty() && content_types.iter().all(|c| c == "opinion");
    let extra = [
        (all_opinion && !f.opinion_default).then_some(Label::Opinion),
        has("datamined").then_some(Label::Datamined),
        has("preprint").then_some(Label::Preprint),
    ];
    let mut labels = source_labels(f);
    let at = labels.iter().position(|l| matches!(l, Label::Primary | Label::Paywalled)).unwrap_or(labels.len());
    labels.splice(at..at, extra.into_iter().flatten());
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use Label::*;

    #[test]
    fn source_labels_table() {
        let none = SourceFlags::default();
        let cases = [
            (none, vec![]),
            (SourceFlags { state_media: true, ..none }, vec![StateMedia]),
            (SourceFlags { state_aligned: true, ..none }, vec![StateAligned]),
            (SourceFlags { state_media: true, state_aligned: true, ..none }, vec![StateMedia]),
            (SourceFlags { opinion_default: true, ..none }, vec![Opinion]),
            (SourceFlags { primary_source: true, ..none }, vec![Primary]),
            (SourceFlags { paywalled: true, ..none }, vec![Paywalled]),
            (
                SourceFlags {
                    state_media: true,
                    state_aligned: true,
                    paywalled: true,
                    primary_source: true,
                    opinion_default: true,
                },
                vec![StateMedia, Opinion, Primary, Paywalled],
            ),
        ];
        for (flags, expected) in cases {
            assert_eq!(source_labels(flags), expected, "{flags:?}");
        }
    }

    #[test]
    fn story_labels_table() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let none = SourceFlags::default();
        let state = SourceFlags { state_media: true, primary_source: true, ..none };
        let cases = [
            (none, s(&[]), vec![]),
            (none, s(&["report"]), vec![]),
            (none, s(&["opinion"]), vec![Opinion]),
            (none, s(&["opinion", "report"]), vec![]),
            (SourceFlags { opinion_default: true, ..none }, s(&["opinion"]), vec![Opinion]),
            (none, s(&["datamined", "report"]), vec![Datamined]),
            (none, s(&["preprint", "report"]), vec![Preprint]),
            (state, s(&["datamined", "preprint"]), vec![StateMedia, Datamined, Preprint, Primary]),
        ];
        for (flags, types, expected) in cases {
            assert_eq!(story_labels(flags, &types), expected, "{flags:?} {types:?}");
        }
    }

    #[test]
    fn text_and_caution() {
        assert_eq!(StateMedia.text(), "state media");
        assert!(StateMedia.is_caution());
        assert!(!Primary.is_caution());
    }
}
