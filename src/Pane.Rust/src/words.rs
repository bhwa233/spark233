use regex::Regex;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;
use windows::Data::Text::{AlternateNormalizationFormat, WordsSegmenter};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::HSTRING;

static ENTITIES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"https?://[^\s，。！？；：<>"“”‘’]+"#, "|",
        r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}", "|",
        r"(?:1[0-9]{2}[ -][0-9]{4}[ -]?[0-9]{4}|1[0-9]{6}[ -][0-9]{4}|0[0-9]{2,3}-[0-9]{7,8}|400-[0-9]{3}-[0-9]{4})", "|",
        r"[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}|[0-9]{4} *年 *[0-9]{1,2} *月 *[0-9]{1,2} *日", "|",
        r"[0-9]{1,2}:[0-9]{2}(?::[0-9]{2})?(?:-[0-9]{1,2}:[0-9]{2}(?::[0-9]{2})?)?", "|",
        r"[A-Za-z]+[0-9]+(?:-[0-9]+)+|[¥￥$]?[0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?%?|[A-Za-z]+(?:\+\+|#)"
    )).expect("word entity pattern")
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    #[default]
    Smart,
    Space,
    Line,
}

pub struct Piece {
    pub range: Range<usize>,
    pub punctuation: bool,
}

pub struct Split {
    pub source: String,
    pub pieces: Vec<Piece>,
}

impl Split {
    pub fn joined(&self, selected: &BTreeSet<usize>, join: Join) -> String {
        let mut joined = String::new();
        let mut run: Option<Range<usize>> = None;
        let mut last = None;
        for &index in selected {
            let piece = &self.pieces[index];
            if last.is_some_and(|last| last + 1 == index) {
                run.as_mut().expect("a selected run").end = piece.range.end;
            } else {
                if let Some(run) = run.take() {
                    append(&mut joined, &self.source[run], join);
                }
                run = Some(piece.range.clone());
            }
            last = Some(index);
        }
        if let Some(run) = run {
            append(&mut joined, &self.source[run], join);
        }
        joined
    }
}

fn append(text: &mut String, run: &str, join: Join) {
    if !text.is_empty() {
        match join {
            Join::Space => text.push(' '),
            Join::Line => text.push_str("\r\n"),
            Join::Smart => {
                if text
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                    && run
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                {
                    text.push(' ');
                }
            }
        }
    }
    text.push_str(run);
}

pub fn split(source: String) -> Split {
    // Windows Runtime activation is paired on the same background thread.
    let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
    let os = initialized
        .then(|| WordsSegmenter::CreateWithLanguage(&HSTRING::from("zh-Hans")).ok())
        .flatten();
    let mut pieces = Vec::new();
    let mut cursor = 0;
    for entity in ENTITIES.find_iter(&source) {
        gap(
            &source[cursor..entity.start()],
            cursor,
            os.as_ref(),
            &mut pieces,
        );
        let text = entity.as_str();
        let text = if text.starts_with("http://") || text.starts_with("https://") {
            text.trim_end_matches(|c| ").,!?;:]}）】》〉」』".contains(c))
        } else {
            text
        };
        cursor = entity.start() + text.len();
        pieces.push(Piece {
            range: entity.start()..cursor,
            punctuation: false,
        });
    }
    gap(&source[cursor..], cursor, os.as_ref(), &mut pieces);
    drop(os);
    if initialized {
        unsafe { RoUninitialize() };
    }
    Split { source, pieces }
}

fn gap(text: &str, offset: usize, os: Option<&WordsSegmenter>, pieces: &mut Vec<Piece>) {
    if text.is_empty() {
        return;
    }
    // Preserve the current fallback for systems without a usable WinRT language segmenter.
    if let Some(tokens) = os.and_then(|os| tokens(os, text).ok()) {
        let mut previous = 0;
        for range in tokens {
            missing(&text[previous..range.start], offset + previous, pieces);
            previous = range.end;
            pieces.push(Piece {
                range: offset + range.start..offset + range.end,
                punctuation: false,
            });
        }
        missing(&text[previous..], offset + previous, pieces);
    } else {
        let mut pending = None::<Range<usize>>;
        for (at, character) in text.char_indices() {
            let end = at + character.len_utf8();
            let han =
                matches!(character as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af);
            if character.is_alphanumeric() && !han {
                pending.get_or_insert(offset + at..offset + end).end = offset + end;
                continue;
            }
            if let Some(range) = pending.take() {
                pieces.push(Piece {
                    range,
                    punctuation: false,
                });
            }
            if !character.is_whitespace() {
                pieces.push(Piece {
                    range: offset + at..offset + end,
                    punctuation: !han,
                });
            }
        }
        if let Some(range) = pending {
            pieces.push(Piece {
                range,
                punctuation: false,
            });
        }
    }
}

fn missing(text: &str, offset: usize, pieces: &mut Vec<Piece>) {
    pieces.extend(text.char_indices().filter_map(|(at, character)| {
        (!character.is_whitespace()).then_some(Piece {
            range: offset + at..offset + at + character.len_utf8(),
            punctuation: true,
        })
    }));
}

fn tokens(os: &WordsSegmenter, text: &str) -> windows::core::Result<Vec<Range<usize>>> {
    let mut offsets: Vec<_> = text
        .char_indices()
        .flat_map(|(at, character)| std::iter::repeat_n(at, character.len_utf16()))
        .collect();
    offsets.push(text.len());
    let collection = os.GetTokens(&HSTRING::from(text))?;
    let mut result = Vec::new();
    let mut taken = 0;
    let total = collection.Size()?;
    for index in 0..total {
        if index < taken {
            continue;
        }
        let token = collection.GetAt(index)?;
        let range = token.SourceTextSegment()?;
        let first = range.StartPosition as usize;
        let mut last = first + range.Length as usize;
        for alternate in token.AlternateForms()? {
            let span = alternate.SourceTextSegment()?;
            if alternate.NormalizationFormat()? != AlternateNormalizationFormat::NotNormalized
                || span.StartPosition != range.StartPosition
            {
                continue;
            }
            let end = first + span.Length as usize;
            if end <= last
                || end >= offsets.len()
                || !text[offsets[first]..offsets[end]]
                    .chars()
                    .all(char::is_alphanumeric)
            {
                continue;
            }
            let mut boundary = first + range.Length as usize;
            for next in index + 1..total {
                let neighbor = collection.GetAt(next)?.SourceTextSegment()?;
                if neighbor.StartPosition as usize != boundary || boundary >= end {
                    break;
                }
                boundary += neighbor.Length as usize;
                if boundary == end {
                    last = end;
                    taken = next + 1;
                    break;
                }
            }
        }
        let range = offsets[first]..offsets[last];
        if !range.is_empty() {
            result.push(range);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_entity_boundaries_and_utf8_offsets() {
        let source = String::from(
            "\u{4e2d}\u{6587}\u{ff0c} test@example.org 2026-12-02 https://example.org/a. \u{1f4cc}",
        );
        let split = split(source.clone());
        let entities: Vec<_> = split
            .pieces
            .iter()
            .map(|piece| &split.source[piece.range.clone()])
            .collect();
        assert!(entities.contains(&"test@example.org"));
        assert!(entities.contains(&"2026-12-02"));
        assert!(entities.contains(&"https://example.org/a"));
        assert!(
            split
                .pieces
                .iter()
                .any(|piece| piece.punctuation && &split.source[piece.range.clone()] == ".")
        );
        let all: BTreeSet<_> = (0..split.pieces.len()).collect();
        assert_eq!(split.joined(&all, Join::Smart), source);
    }

    #[test]
    fn join_inserts_separators_only_between_disjoint_runs() {
        let split = Split {
            source: "alpha beta, gamma \u{4e2d}".to_owned(),
            pieces: [0..5, 6..10, 10..11, 12..17, 18..21]
                .into_iter()
                .map(|range| Piece {
                    range,
                    punctuation: false,
                })
                .collect(),
        };
        let selected = BTreeSet::from([0, 1, 3, 4]);
        assert_eq!(
            split.joined(&selected, Join::Smart),
            "alpha beta gamma \u{4e2d}"
        );
        assert_eq!(
            split.joined(&selected, Join::Line),
            "alpha beta\r\ngamma \u{4e2d}"
        );
    }
}
