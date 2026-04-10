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
    fn text_and_caution() {
        assert_eq!(StateMedia.text(), "state media");
        assert!(StateMedia.is_caution());
        assert!(!Primary.is_caution());
    }
}
