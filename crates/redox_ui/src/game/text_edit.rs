//! Caller-held editing state for game text fields (F11-01).
//!
//! The widget tree only ever sees a snapshot ([`TextEditDisplay`]); the host owns this
//! state, forwards committed IME text into [`TextEditState::insert_text`] and mirrors the
//! IME composition via [`TextEditState::set_preedit`]. The composition is displayed at the
//! cursor but never merged into the value — it enters exactly once, when the host inserts
//! the committed text. Cursor and selection are byte indices, always on char boundaries.

/// A snapshot of the field for layout/painting: the composed display string plus the
/// byte ranges (into `text`) of the caret, the IME preedit and the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditDisplay {
    /// Value with the preedit spliced in at the cursor (or the bare value).
    pub text: String,
    /// Caret byte index into `text` (after the preedit when one is showing).
    pub cursor: usize,
    /// Byte range of the IME composition inside `text`, if any.
    pub preedit: Option<(usize, usize)>,
    /// Byte range of the selection inside `text`, if non-empty.
    pub selection: Option<(usize, usize)>,
}

/// Editing state of one text field, held by the caller.
#[derive(Clone, Debug, Default)]
pub struct TextEditState {
    value: String,
    cursor: usize,
    anchor: Option<usize>,
    editing: bool,
    preedit: Option<(String, Option<(usize, usize)>)>,
}

impl TextEditState {
    /// A field holding `initial`, caret at the end, not editing.
    pub fn new(initial: &str) -> Self {
        Self {
            cursor: initial.len(),
            value: initial.to_owned(),
            ..Self::default()
        }
    }

    /// The committed text (never includes the IME composition).
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Caret byte index into [`value`](Self::value); always on a char boundary.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether the field is capturing keys and IME text.
    pub fn is_editing(&self) -> bool {
        self.editing
    }

    /// Enters/leaves editing. Leaving clears the composition and the selection
    /// (mirroring `TextInput::set_wants_text(false)`), keeping the value.
    pub fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
        if !editing {
            self.preedit = None;
            self.anchor = None;
        }
    }

    /// The active selection as a normalized byte range, if non-empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let (start, end) = self.selection_range();
        (start != end).then_some((start, end))
    }

    fn selection_range(&self) -> (usize, usize) {
        match self.anchor {
            Some(anchor) => (anchor.min(self.cursor), anchor.max(self.cursor)),
            None => (self.cursor, self.cursor),
        }
    }

    /// Inserts committed text at the caret, replacing the selection. Control
    /// characters are dropped (the same filter as `redox_input::TextInput`).
    pub fn insert_text(&mut self, text: &str) {
        for ch in text.chars().filter(|c| !c.is_control()) {
            let (start, end) = self.selection_range();
            self.value.replace_range(start..end, &ch.to_string());
            self.cursor = start + ch.len_utf8();
            self.anchor = None;
        }
    }

    /// Deletes the selection, or the character before the caret.
    pub fn backspace(&mut self) {
        let (start, end) = self.selection_range();
        if start != end {
            self.value.replace_range(start..end, "");
            self.cursor = start;
        } else if self.cursor > 0 {
            let prev = prev_boundary(&self.value, self.cursor);
            self.value.replace_range(prev..self.cursor, "");
            self.cursor = prev;
        }
        self.anchor = None;
    }

    /// Deletes the selection, or the character after the caret.
    pub fn delete(&mut self) {
        let (start, end) = self.selection_range();
        if start != end {
            self.value.replace_range(start..end, "");
            self.cursor = start;
        } else if self.cursor < self.value.len() {
            let next = next_boundary(&self.value, self.cursor);
            self.value.replace_range(self.cursor..next, "");
        }
        self.anchor = None;
    }

    /// Moves the caret one character left; with `extend`, grows the selection,
    /// otherwise a selection collapses to its start.
    pub fn move_left(&mut self, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
            self.cursor = prev_boundary(&self.value, self.cursor);
            return;
        }
        if let Some((start, _)) = self.selection() {
            self.cursor = start;
        } else {
            self.cursor = prev_boundary(&self.value, self.cursor);
        }
        self.anchor = None;
    }

    /// Moves the caret one character right (see [`move_left`](Self::move_left)).
    pub fn move_right(&mut self, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
            self.cursor = next_boundary(&self.value, self.cursor);
            return;
        }
        if let Some((_, end)) = self.selection() {
            self.cursor = end;
        } else {
            self.cursor = next_boundary(&self.value, self.cursor);
        }
        self.anchor = None;
    }

    /// Moves the caret to the start (see [`move_left`](Self::move_left) for `extend`).
    pub fn move_home(&mut self, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = 0;
    }

    /// Moves the caret past the last character (see [`move_left`](Self::move_left)).
    pub fn move_end(&mut self, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = self.value.len();
    }

    /// Selects the whole value.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.value.len();
    }

    /// Mirrors the IME composition (display only; an empty text clears it).
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        self.preedit = (!text.is_empty()).then(|| (text.to_owned(), cursor));
    }

    /// Drops the mirrored composition (on commit the host inserts the text instead).
    pub fn clear_preedit(&mut self) {
        self.preedit = None;
    }

    /// The composed display snapshot for layout/painting.
    pub fn display(&self) -> TextEditDisplay {
        let (before, after) = self.value.split_at(self.cursor);
        let (preedit_text, preedit_range) = match &self.preedit {
            Some((text, _)) => (
                text.as_str(),
                Some((before.len(), before.len() + text.len())),
            ),
            None => ("", None),
        };
        let selection = self.selection().map(|(start, end)| {
            let shift_start = if start >= self.cursor {
                preedit_text.len()
            } else {
                0
            };
            let shift_end = if end > self.cursor {
                preedit_text.len()
            } else {
                0
            };
            (start + shift_start, end + shift_end)
        });
        TextEditDisplay {
            text: format!("{before}{preedit_text}{after}"),
            cursor: before.len() + preedit_text.len(),
            preedit: preedit_range,
            selection,
        }
    }
}

fn prev_boundary(text: &str, index: usize) -> usize {
    // Extended grapheme clusters (UAX #29), not scalar values: "e" + combining
    // acute is one caret stop, as is an emoji ZWJ sequence.
    use unicode_segmentation::UnicodeSegmentation;
    text[..index]
        .grapheme_indices(true)
        .last()
        .map_or(0, |(at, _)| at)
}

fn next_boundary(text: &str, index: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text[index..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(at, _)| index + at)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn insert_at_a_mid_cursor_and_selection_replace() {
        let mut state = TextEditState::new("hello");
        state.move_left(false);
        state.move_left(false);
        state.insert_text("X");
        assert_eq!(state.value(), "helXlo");
        assert_eq!(state.cursor(), 4, "caret after X");
        state.move_right(true);
        state.move_right(true); // selection "lo"
        state.insert_text("日本");
        assert_eq!(state.value(), "helX日本");
        assert_eq!(state.cursor(), state.value().len());
    }

    #[test]
    fn backspace_and_delete_respect_char_boundaries() {
        let mut state = TextEditState::new("a日本b");
        assert_eq!(state.cursor(), state.value().len());
        state.backspace(); // removes b
        state.backspace(); // removes 本 (3 bytes)
        assert_eq!(state.value(), "a日");
        assert!(state.value().is_char_boundary(state.cursor()));
        state.move_home(false);
        state.backspace(); // no-op at 0
        assert_eq!(state.value(), "a日");
        state.delete();
        assert_eq!(state.value(), "日");
        state.select_all();
        state.backspace();
        assert_eq!(state.value(), "");
    }

    #[test]
    fn backspace_deletes_a_whole_grapheme_cluster() {
        // "e" + combining acute (U+0301) is one extended grapheme cluster;
        // scalar-wise backspace used to leave the bare "e" behind.
        let mut state = TextEditState::new("e\u{301}x");
        state.backspace(); // removes x
        assert_eq!(state.value(), "e\u{301}");
        state.backspace(); // removes the whole cluster
        assert_eq!(state.value(), "");
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn preedit_stays_out_of_the_value_until_committed_text_is_inserted() {
        let mut state = TextEditState::new("");
        state.set_editing(true);
        state.set_preedit("にほ", Some((0, 3)));
        assert_eq!(state.value(), "", "composition is display-only");
        let display = state.display();
        assert_eq!(display.text, "にほ");
        assert_eq!(display.preedit, Some((0, 6)), "two 3-byte characters");
        assert_eq!(display.cursor, 6);

        // The IME commits: host clears the composition and inserts the typed text.
        state.clear_preedit();
        state.insert_text("日本");
        assert_eq!(state.value(), "日本", "committed text lands exactly once");
    }

    #[test]
    fn blur_clears_preedit_and_selection_but_keeps_the_value() {
        let mut state = TextEditState::new("abc");
        state.set_editing(true);
        state.set_preedit("x", None);
        state.select_all();
        state.set_editing(false);
        assert!(!state.is_editing());
        assert_eq!(state.value(), "abc");
        assert!(state.selection().is_none());
        assert_eq!(state.display().preedit, None);
    }

    #[test]
    fn display_segments_split_at_the_caret_with_selection_shifted_past_preedit() {
        let mut state = TextEditState::new("abcd");
        state.move_left(false);
        state.move_left(false); // cursor at byte 2
        state.set_preedit("XY", None);
        let display = state.display();
        assert_eq!(display.text, "abXYcd");
        assert_eq!(display.cursor, 4, "caret after the composition");
        assert_eq!(display.preedit, Some((2, 4)));

        // Extending the selection leftwards selects further value characters; in display
        // coordinates they sit after the spliced composition.
        state.move_left(true); // anchor 2, caret 1: selection is "b"
        let display = state.display();
        assert_eq!(display.text, "aXYbcd", "the composition follows the caret");
        assert_eq!(display.preedit, Some((1, 3)));
        assert_eq!(
            display.selection,
            Some((3, 4)),
            "selection shifted by the preedit"
        );
    }
}
