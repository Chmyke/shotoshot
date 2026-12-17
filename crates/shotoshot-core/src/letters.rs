//! ROLE: Letters of a text in a colour of their own (Mickael, 2026-12-17: a colour chosen
//! while typing goes to the letters typed next, or to the letters selected in the field), and
//! the bookkeeping that keeps those colours on their letters while a field is edited.
//! OWNER: Pure data; each platform's text field feeds `LetterInks` its own text units (UTF-16
//! on Windows, UTF-8 bytes on Linux).
//! INVARIANTS: Spans count characters (Unicode scalar values), are sorted, disjoint, non-empty
//! and within the text; a letter outside every span has the text's own ink.

/// Characters `start..end` of a text drawn in `color` instead of the text's own ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorSpan {
    pub start: usize,
    pub end: usize,
    pub color: [u8; 3],
}

/// Whether `spans` follow the invariants for a text of `letters` characters.
pub fn spans_valid(spans: &[ColorSpan], letters: usize) -> bool {
    let mut reached = 0;
    spans.iter().all(|s| {
        let fits = s.start >= reached && s.start < s.end && s.end <= letters;
        reached = s.end;
        fits
    })
}

/// The colour of each character, `None` for the text's own ink.
pub fn letter_colors(spans: &[ColorSpan], letters: usize) -> Vec<Option<[u8; 3]>> {
    let mut colors = vec![None; letters];
    for s in spans {
        for c in colors.iter_mut().take(s.end.min(letters)).skip(s.start) {
            *c = Some(s.color);
        }
    }
    colors
}

/// Spans of the characters whose colour is set, neighbours of one colour joined.
pub fn spans_of(colors: &[Option<[u8; 3]>]) -> Vec<ColorSpan> {
    let mut spans: Vec<ColorSpan> = Vec::new();
    for (i, color) in colors.iter().enumerate() {
        let Some(color) = *color else { continue };
        match spans.last_mut() {
            Some(last) if last.end == i && last.color == color => last.end = i + 1,
            _ => spans.push(ColorSpan {
                start: i,
                end: i + 1,
                color,
            }),
        }
    }
    spans
}

/// Runs of `text` that share a colour, as byte ranges with the colour (`None`: the text's own
/// ink), in order and covering the whole text: what a renderer draws piece by piece.
pub fn colored_runs(
    text: &str,
    spans: &[ColorSpan],
) -> Vec<(std::ops::Range<usize>, Option<[u8; 3]>)> {
    let mut runs: Vec<(std::ops::Range<usize>, Option<[u8; 3]>)> = Vec::new();
    let mut span = spans.iter().peekable();
    for (letter, (byte, c)) in text.char_indices().enumerate() {
        while span.next_if(|s| s.end <= letter).is_some() {}
        let color = span.peek().filter(|s| s.start <= letter).map(|s| s.color);
        let end = byte + c.len_utf8();
        match runs.last_mut() {
            Some((range, last)) if *last == color => range.end = end,
            _ => runs.push((byte..end, color)),
        }
    }
    runs
}

/// Each span of `text` as a range of field `units`, with its colour: what a text layout
/// counted in those units colours.
pub fn unit_ranges(
    text: &str,
    spans: &[ColorSpan],
    units: Units,
) -> Vec<(std::ops::Range<usize>, [u8; 3])> {
    let mut starts = Vec::with_capacity(text.len() + 1);
    let mut unit = 0;
    for c in text.chars() {
        starts.push(unit);
        unit += units.len(c);
    }
    starts.push(unit);
    spans
        .iter()
        .filter_map(|s| Some((*starts.get(s.start)?..*starts.get(s.end)?, s.color)))
        .collect()
}

/// The colours of the letters of a text being typed, kept on their letters as the field's
/// text changes, whatever changed it: typing, deleting, pasting, the field's own undo.
/// Units are the field's (UTF-16 code units or UTF-8 bytes); a character spread over several
/// units has the colour of its first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LetterInks {
    known: Vec<u32>,
    colors: Vec<Option<[u8; 3]>>,
    /// The colour the next letters typed get; `None` for the text's own ink.
    pub pen: Option<[u8; 3]>,
}

impl LetterInks {
    /// A field of `units` opened on `text`, whose characters are coloured by `spans`.
    pub fn open(text: &str, spans: &[ColorSpan], units: Units) -> Self {
        let letters = letter_colors(spans, text.chars().count());
        let mut known = Vec::new();
        let mut colors = Vec::new();
        for (c, color) in text.chars().zip(letters) {
            let encoded = units.encode(c);
            colors.extend(std::iter::repeat_n(color, encoded.len()));
            known.extend(encoded);
        }
        Self {
            known,
            colors,
            pen: None,
        }
    }
    /// Takes the field's new text, `caret` units in: what was removed takes its colours away,
    /// what was put in gets the pen's. The changed stretch is the one ending at the caret,
    /// so a letter typed next to the same letter takes the colour of the one just typed.
    pub fn follow<U: Copy + Into<u32>>(&mut self, units: &[U], caret: usize) {
        let new: Vec<u32> = units.iter().map(|&u| u.into()).collect();
        if new == self.known {
            return;
        }
        let prefix = self
            .known
            .iter()
            .zip(&new)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = self
            .known
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take_while(|(a, b)| a == b)
            .count()
            .min(new.len().saturating_sub(caret.min(new.len())));
        let prefix = prefix
            .min(new.len() - suffix)
            .min(self.known.len() - suffix.min(self.known.len()));
        let suffix = suffix.min(self.known.len() - prefix);
        let removed = prefix..self.known.len() - suffix;
        let added = new.len() - suffix - prefix;
        self.colors
            .splice(removed, std::iter::repeat_n(self.pen, added));
        self.known = new;
    }
    /// Gives `color` to the letters of `units` (field units, start to end).
    pub fn paint(&mut self, units: std::ops::Range<usize>, color: Option<[u8; 3]>) {
        let end = units.end.min(self.colors.len());
        for c in &mut self.colors[units.start.min(end)..end] {
            *c = color;
        }
    }
    /// A colour chosen while the field is open, `selection` in field units: the letters
    /// selected take it, and so do the letters typed next. True when the field holds no
    /// letter yet: the text's own ink should take it instead, as before any letter.
    pub fn choose(&mut self, selection: std::ops::Range<usize>, color: Option<[u8; 3]>) -> bool {
        if self.colors.is_empty() {
            self.pen = None;
            return true;
        }
        if selection.end > selection.start {
            self.paint(selection, color);
        }
        self.pen = color;
        false
    }
    /// Every letter back to the text's own ink, the pen too.
    pub fn clear(&mut self) {
        self.colors.fill(None);
        self.pen = None;
    }
    /// The colour of the character starting at each unit of `text`, as spans.
    pub fn spans(&self, text: &str, units: Units) -> Vec<ColorSpan> {
        let mut unit = 0;
        let colors: Vec<_> = text
            .chars()
            .map(|c| {
                let color = self.colors.get(unit).copied().flatten();
                unit += units.len(c);
                color
            })
            .collect();
        spans_of(&colors)
    }
    /// The colour of each field unit, `None` for the text's own ink.
    pub fn unit_colors(&self) -> &[Option<[u8; 3]>] {
        &self.colors
    }
}

/// The spans a text of `letters` characters keeps once committed over its own ink `base`
/// (`None` when it has none to compare, as a panel's automatic one): spans of the base's
/// colour go, and letters all of one colour make that the text's ink, returned with no span.
pub fn settle(
    spans: Vec<ColorSpan>,
    letters: usize,
    base: Option<[u8; 3]>,
) -> (Option<[u8; 3]>, Vec<ColorSpan>) {
    let spans: Vec<_> = spans
        .into_iter()
        .filter(|s| Some(s.color) != base)
        .collect();
    match spans.as_slice() {
        [whole] if whole.start == 0 && whole.end == letters => (Some(whole.color), Vec::new()),
        _ => (None, spans),
    }
}

/// What a field counts in: UTF-16 code units (Windows' EDIT) or UTF-8 bytes (`TextField`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Units {
    Utf16,
    Utf8,
}
impl Units {
    pub fn len(self, c: char) -> usize {
        match self {
            Self::Utf16 => c.len_utf16(),
            Self::Utf8 => c.len_utf8(),
        }
    }
    fn encode(self, c: char) -> Vec<u32> {
        match self {
            Self::Utf16 => c
                .encode_utf16(&mut [0; 2])
                .iter()
                .map(|&u| u.into())
                .collect(),
            Self::Utf8 => c.encode_utf8(&mut [0; 4]).bytes().map(u32::from).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RED: Option<[u8; 3]> = Some([255, 0, 0]);
    const BLUE: Option<[u8; 3]> = Some([0, 0, 255]);

    fn typed(inks: &mut LetterInks, text: &str) {
        let units: Vec<u8> = text.bytes().collect();
        inks.follow(&units, units.len());
    }

    #[test]
    fn a_colour_chosen_while_typing_goes_to_the_next_letters_only() {
        let mut inks = LetterInks::default();
        typed(&mut inks, "ab");
        inks.pen = RED;
        typed(&mut inks, "abc");
        typed(&mut inks, "abcd");
        inks.pen = BLUE;
        typed(&mut inks, "abcde");
        assert_eq!(inks.unit_colors(), [None, None, RED, RED, BLUE]);
        assert_eq!(
            inks.spans("abcde", Units::Utf8),
            [
                ColorSpan {
                    start: 2,
                    end: 4,
                    color: [255, 0, 0]
                },
                ColorSpan {
                    start: 4,
                    end: 5,
                    color: [0, 0, 255]
                }
            ]
        );
    }

    #[test]
    fn letters_typed_beside_the_same_letter_take_the_pen() {
        // "aa" in red, then an "a" typed in blue at the start: the caret says which is new.
        let mut inks = LetterInks {
            pen: RED,
            ..Default::default()
        };
        typed(&mut inks, "aa");
        inks.pen = BLUE;
        inks.follow(b"aaa".as_slice(), 1);
        assert_eq!(inks.unit_colors(), [BLUE, RED, RED]);
        // Deleting the middle one keeps the others' colours.
        inks.follow(b"aa".as_slice(), 1);
        assert_eq!(inks.unit_colors(), [BLUE, RED]);
    }

    #[test]
    fn a_selection_is_painted_and_a_paste_replaces_it_in_the_pen() {
        let mut inks = LetterInks::default();
        typed(&mut inks, "hello");
        inks.paint(1..3, RED);
        assert_eq!(inks.unit_colors(), [None, RED, RED, None, None]);
        inks.pen = BLUE;
        inks.follow(b"hXYlo".as_slice(), 3);
        assert_eq!(inks.unit_colors(), [None, BLUE, BLUE, None, None]);
    }

    #[test]
    fn spans_survive_a_field_in_utf16_and_one_in_utf8() {
        let text = "é😀a";
        let spans = [ColorSpan {
            start: 1,
            end: 2,
            color: [1, 2, 3],
        }];
        for units in [Units::Utf16, Units::Utf8] {
            let inks = LetterInks::open(text, &spans, units);
            assert_eq!(inks.spans(text, units), spans);
            let typed: Vec<u32> = text.chars().flat_map(|c| units.encode(c)).collect();
            assert_eq!(inks.known, typed);
        }
        assert_eq!(unit_ranges(text, &spans, Units::Utf16), [(1..3, [1, 2, 3])]);
        assert_eq!(
            colored_runs(text, &spans),
            [(0..2, None), (2..6, Some([1, 2, 3])), (6..7, None)]
        );
    }

    #[test]
    fn a_colour_with_no_letter_yet_is_the_texts_and_one_colour_settles_into_it() {
        let mut inks = LetterInks::default();
        assert!(inks.choose(0..0, RED), "nothing typed: the text's own ink");
        typed(&mut inks, "ab");
        assert!(!inks.choose(0..2, RED));
        let spans = inks.spans("ab", Units::Utf8);
        assert_eq!(settle(spans.clone(), 2, None), (RED, Vec::new()));
        assert_eq!(
            settle(spans, 2, RED),
            (None, Vec::new()),
            "the base's colour"
        );
        inks.pen = BLUE;
        typed(&mut inks, "abc");
        let (base, kept) = settle(inks.spans("abc", Units::Utf8), 3, RED);
        assert_eq!(base, None);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn spans_are_checked_against_their_text() {
        let span = |start, end| ColorSpan {
            start,
            end,
            color: [0; 3],
        };
        assert!(spans_valid(&[span(0, 2), span(2, 3)], 3));
        assert!(!spans_valid(&[span(0, 2), span(1, 3)], 3), "overlap");
        assert!(!spans_valid(&[span(1, 1)], 3), "empty");
        assert!(!spans_valid(&[span(2, 4)], 3), "past the end");
        assert!(!spans_valid(&[span(2, 3), span(0, 1)], 3), "unsorted");
    }
}
