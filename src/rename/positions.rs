//! All offsets refer to the original bytes. Keep both sides of each edit so
//! translating a span costs two binary searches, even for a large function.
use lite::ast::{FileId, Span};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Positions {
    pub files: BTreeMap<FileId, Vec<Edit>>,
    shorthand: Option<Span>,
}

pub(super) struct Edit {
    pub old: Span,
    pub replacement: String,
    new_end: usize,
}

impl Positions {
    pub fn new(
        mut spans: Vec<Span>,
        to: &str,
        shorthand: Option<(Span, &str)>,
    ) -> Result<Self, String> {
        spans.sort_unstable();
        spans.dedup();
        let mut positions = Positions {
            shorthand: shorthand.map(|s| s.0),
            ..Default::default()
        };
        for old in spans {
            let edits = positions.files.entry(old.file).or_default();
            let (prev, next) = edits.last().map_or((0, 0), |e| (e.old.end, e.new_end));
            if old.context != 0 || prev > old.start || old.start >= old.end {
                return Err("改名位置重叠或没有唯一原文区间".into());
            }
            let replacement = match shorthand {
                Some((span, field)) if span == old => format!("{field}: {to}"),
                _ => to.into(),
            };
            let new_end = next + (old.start - prev) + replacement.len();
            edits.push(Edit {
                old,
                replacement,
                new_end,
            });
        }
        Ok(positions)
    }

    pub fn span(&self, s: Span) -> Span {
        let Some(edits) = self.files.get(&s.file) else {
            return s;
        };
        let translate = |offset| {
            let n = edits.partition_point(|edit| edit.old.end <= offset);
            if n == 0 {
                return offset;
            }
            let prev = &edits[n - 1];
            prev.new_end + (offset - prev.old.end)
        };
        Span {
            start: translate(s.start),
            end: translate(s.end),
            ..s
        }
    }

    // In "Field: local", only the suffix declares the local. The field
    // reference still occupies the original token at the start of the edit.
    pub fn declaration(&self, s: Span) -> Span {
        let mut mapped = self.span(s);
        if Some(s) == self.shorthand {
            mapped.start += s.end - s.start + 2;
        }
        mapped
    }

    pub fn usage(&self, s: Span) -> Span {
        let mut mapped = self.span(s);
        if Some(s) == self.shorthand {
            mapped.end = mapped.start + (s.end - s.start);
        }
        mapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_shorthand_and_shorter_uses_in_original_bytes() {
        let decl = Span::at(1, 8, 12);
        let read = Span::at(1, 19, 23);
        let next = Span::at(1, 24, 28);
        let positions =
            Positions::new(vec![next, read, decl, read], "x", Some((decl, "Code"))).unwrap();
        assert_eq!(positions.files[&1][0].replacement, "Code: x");
        assert_eq!(positions.declaration(decl), Span::at(1, 14, 15));
        assert_eq!(positions.usage(decl), decl);
        assert_eq!(positions.usage(read), Span::at(1, 22, 23));
        assert_eq!(positions.usage(next), Span::at(1, 24, 25));
        assert_eq!(positions.span(Span::at(1, 2, 33)), Span::at(1, 2, 30));
        assert_eq!(positions.span(Span::at(2, 9, 20)), Span::at(2, 9, 20));
    }

    #[test]
    fn refuses_overlapping_or_synthetic_edits() {
        let edit = Span::new(3, 9);
        assert!(Positions::new(vec![edit, Span::new(7, 10)], "x", None).is_err());
        assert!(Positions::new(vec![Span { context: 1, ..edit }], "x", None).is_err());
    }
}
