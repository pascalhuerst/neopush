//! Shadow buffer for the 4 x 68 character display.
//!
//! Physically the display consists of four 17 character blocks per line.
//! Above/below the eight encoders and button pairs sit eight "cells" of
//! 8 characters; two cells share one block with a spare character between.

pub const LINES: usize = 4;
pub const LINE_LEN: usize = 68;
pub const CELLS: usize = 8;
pub const CELL_LEN: usize = 8;
/// Start column of each of the eight cells.
pub const CELL_START: [usize; CELLS] = [0, 9, 17, 26, 34, 43, 51, 60];

/// Special glyphs of the display character set (named in hardpush).
pub mod glyph {
    pub const UP_ARROW: u8 = 0;
    pub const DOWN_ARROW: u8 = 1;
    pub const THREE_HORIZONTAL_LINES: u8 = 2;
    pub const TWO_VERTICAL_LINES: u8 = 5;
    pub const DASHES: u8 = 6;
    pub const FOLDER: u8 = 7;
    pub const FLAT: u8 = 27;
    pub const ELLIPSIS: u8 = 28;
    pub const FULL_BLOCK: u8 = 29;
    pub const RIGHT_ARROW: u8 = 30;
    pub const LEFT_ARROW: u8 = 31;
}

#[derive(Clone)]
pub struct Display {
    lines: [[u8; LINE_LEN]; LINES],
    dirty: [bool; LINES],
}

impl Default for Display {
    fn default() -> Self {
        Self::new()
    }
}

impl Display {
    /// A blank display with every line marked dirty.
    pub const fn new() -> Self {
        Self { lines: [[b' '; LINE_LEN]; LINES], dirty: [true; LINES] }
    }

    pub fn line(&self, line: usize) -> &[u8; LINE_LEN] {
        &self.lines[line]
    }

    /// Writes raw character codes starting at `col`, clipped to the line.
    pub fn write_bytes(&mut self, line: usize, col: usize, bytes: &[u8]) {
        if line >= LINES {
            return;
        }
        for (i, &b) in bytes.iter().enumerate() {
            let Some(slot) = self.lines[line].get_mut(col + i) else { break };
            let c = if b < 0x80 { b } else { b'?' };
            if *slot != c {
                *slot = c;
                self.dirty[line] = true;
            }
        }
    }

    /// Writes text starting at `col`. Non ASCII characters become `?`.
    pub fn write(&mut self, line: usize, col: usize, text: &str) {
        for (i, ch) in text.chars().enumerate() {
            let c = if ch.is_ascii() { ch as u8 } else { b'?' };
            self.write_bytes(line, col + i, &[c]);
        }
    }

    /// Writes `text` into `len` columns starting at `col`, padded with
    /// spaces and truncated. Only marks the line dirty if something changed.
    pub fn write_padded(&mut self, line: usize, col: usize, len: usize, text: &str) {
        let mut chars = text.chars();
        for i in 0..len {
            let c = match chars.next() {
                Some(ch) if ch.is_ascii() => ch as u8,
                Some(_) => b'?',
                None => b' ',
            };
            self.write_bytes(line, col + i, &[c]);
        }
    }

    /// Replaces a whole line, padding with spaces.
    pub fn set_line(&mut self, line: usize, text: &str) {
        self.write_padded(line, 0, LINE_LEN, text);
    }

    /// Writes text into one of the eight cells, padded/truncated to 8 characters.
    pub fn set_cell(&mut self, line: usize, cell: usize, text: &str) {
        if cell < CELLS {
            self.write_padded(line, CELL_START[cell], CELL_LEN, text);
        }
    }

    pub fn fill(&mut self, line: usize, col: usize, len: usize, c: u8) {
        for i in col..(col + len).min(LINE_LEN) {
            self.write_bytes(line, i, &[c]);
        }
    }

    pub fn clear(&mut self) {
        for line in 0..LINES {
            self.fill(line, 0, LINE_LEN, b' ');
        }
    }

    pub fn is_dirty(&self, line: usize) -> bool {
        self.dirty[line]
    }
    pub fn mark_clean(&mut self, line: usize) {
        self.dirty[line] = false;
    }
    pub fn mark_all_dirty(&mut self) {
        self.dirty = [true; LINES];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_tracking_and_clipping() {
        let mut d = Display::new();
        for l in 0..LINES {
            d.mark_clean(l);
        }
        d.write(1, 66, "abcdef");
        assert!(d.is_dirty(1) && !d.is_dirty(0));
        assert_eq!(&d.line(1)[66..], b"ab");
        d.mark_clean(1);
        d.write(1, 66, "ab");
        d.set_line(0, "");
        d.set_cell(1, 0, "");
        assert!(!d.is_dirty(1) && !d.is_dirty(0), "unchanged text must not mark dirty");
    }

    #[test]
    fn cells() {
        let mut d = Display::new();
        d.set_cell(0, 1, "0123456789");
        assert_eq!(&d.line(0)[9..17], b"01234567");
        d.set_cell(0, 1, "ab");
        assert_eq!(&d.line(0)[9..17], b"ab      ");
        d.write(0, 0, "\u{e4}");
        assert_eq!(d.line(0)[0], b'?');
    }
}
