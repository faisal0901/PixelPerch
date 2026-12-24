//! The little of Markdown that answers use: bold words, code, headings, lists
//! and links. Read into plain text and the places in it that look different,
//! so that all of it stays one piece of laid-out text.

use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_TEXT_RANGE, IDWriteTextLayout};
use windows::core::w;

use crate::config::Rgba;
use crate::layout::RectF;
use crate::ui::painter::{Painter, TextStyle};

/// The height of a line, and where the letters stand in it, next to their size.
const LINE: f32 = 1.43;
const BASELINE: f32 = 1.1;
/// Boxes behind code, at most.
const MOST_BOXES: usize = 64;

/// From, and how many (in UTF-16, as DirectWrite counts).
type Span = (u32, u32);

#[derive(Debug, Default, PartialEq)]
pub struct Words {
    pub text: String,
    bold: Vec<Span>,
    code: Vec<Span>,
    /// Whole lines of code.
    blocks: Vec<Span>,
}

impl Words {
    fn at(&self) -> u32 {
        self.text.encode_utf16().count() as u32
    }

    /// One line without the marks for bold, code and links. On the `last` one a
    /// mark may still wait for its other half: the text is being written.
    fn line(&mut self, s: &str, last: bool) {
        let mut rest = s;
        let mut bold: Option<u32> = None;
        while let Some(c) = rest.chars().next() {
            if let Some(after) = rest.strip_prefix("**")
                && (bold.is_some() || after.contains("**") || last)
            {
                match bold.take() {
                    Some(from) => self.bold.push((from, self.at() - from)),
                    None => bold = Some(self.at()),
                }
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix('`')
                && (after.contains('`') || last)
            {
                let (code, more) = after.split_once('`').unwrap_or((after, ""));
                let from = self.at();
                self.text.push_str(code);
                self.code.push((from, self.at() - from));
                rest = more;
                continue;
            }
            if let Some((name, more)) = link(rest) {
                self.text.push_str(name);
                rest = more;
                continue;
            }
            self.text.push(c);
            rest = &rest[c.len_utf8()..];
        }
        if let Some(from) = bold {
            self.bold.push((from, self.at() - from));
        }
    }
}

/// The words of a link at the start of `s`, and what follows it.
fn link(s: &str) -> Option<(&str, &str)> {
    let (name, after) = s.strip_prefix('[')?.split_once("](")?;
    let (_, more) = after.split_once(')')?;
    (!name.is_empty() && !name.contains(['[', '\n'])).then_some((name, more))
}

pub fn read(s: &str) -> Words {
    let mut out = Words::default();
    let mut block: Option<u32> = None;
    let mut first = true;
    let mut lines = s.lines().peekable();
    while let Some(line) = lines.next() {
        let bare = line.trim_start();
        if bare.starts_with("```") {
            block = match block {
                Some(from) => {
                    out.blocks.push((from, out.at().saturating_sub(from)));
                    None
                }
                None => Some(out.at() + u32::from(!first)),
            };
            continue;
        }
        if !std::mem::take(&mut first) {
            out.text.push('\n');
        }
        if block.is_some() {
            out.text.push_str(&line.replace('\t', "    "));
            continue;
        }
        let last = lines.peek().is_none();
        let heading = bare.trim_start_matches('#');
        if heading.len() < bare.len() && heading.starts_with(' ') {
            let from = out.at();
            out.line(heading.trim_start(), last);
            out.bold.push((from, out.at() - from));
        } else if let Some(item) = bare.strip_prefix("- ").or_else(|| bare.strip_prefix("* ")) {
            out.text.push_str(&line[..line.len() - bare.len()]);
            out.text.push_str("•  ");
            out.line(item, last);
        } else {
            out.line(line, last);
        }
    }
    // Still being written.
    if let Some(from) = block {
        out.blocks.push((from, out.at().saturating_sub(from)));
    }
    for spans in [&mut out.bold, &mut out.code, &mut out.blocks] {
        spans.retain(|s| s.1 > 0);
    }
    out
}

/// Laid out `w` wide.
pub struct Laid {
    pub lines: IDWriteTextLayout,
    code: Vec<Span>,
    blocks: Vec<Span>,
}

pub fn lay(p: &Painter, s: &str, w: f32, size: f32) -> Option<Laid> {
    let words = read(s);
    let lines = p.lines(&words.text, w, &TextStyle { size, ..TextStyle::default() })?;
    let range = |s: &Span| DWRITE_TEXT_RANGE { startPosition: s.0, length: s.1 };
    unsafe {
        let _ = lines.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, (size * LINE).round(), (size * BASELINE).round());
        for s in &words.bold {
            let _ = lines.SetFontWeight(DWRITE_FONT_WEIGHT(650), range(s));
        }
        for s in words.code.iter().chain(&words.blocks) {
            let _ = lines.SetFontFamilyName(w!("Consolas"), range(s));
            let _ = lines.SetFontSize(size - 1.0, range(s));
        }
    }
    Some(Laid { lines, code: words.code, blocks: words.blocks })
}

impl Laid {
    /// Where the letters of `s` are, with the text at (0, 0).
    fn boxes(&self, s: &Span) -> Vec<RectF> {
        let mut found = vec![DWRITE_HIT_TEST_METRICS::default(); MOST_BOXES];
        let mut n = 0;
        // More than fit: the first ones are still filled in.
        let _ = unsafe { self.lines.HitTestTextRange(s.0, s.1, 0.0, 0.0, Some(&mut found), &mut n) };
        found.iter().take((n as usize).min(MOST_BOXES)).map(|m| RectF { x: m.left, y: m.top, w: m.width, h: m.height }).collect()
    }

    pub fn draw(&self, p: &mut Painter, x: f32, y: f32, w: f32, c: Rgba) {
        let back = Rgba(c.0, c.1, c.2, 0x1E);
        for s in &self.blocks {
            let all = self.boxes(s);
            if let (Some(a), Some(b)) = (all.first(), all.last()) {
                p.round_rect(RectF { x: x - 5.0, y: y + a.y - 2.0, w: w + 5.0, h: b.y + b.h - a.y + 4.0 }, 8.0, back);
            }
        }
        for b in self.code.iter().flat_map(|s| self.boxes(s)) {
            p.round_rect(RectF { x: x + b.x - 2.0, y: y + b.y + 1.0, w: b.w + 4.0, h: b.h - 2.0 }, 4.0, back);
        }
        p.draw_lines(&self.lines, x, y, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of the text that `spans` name.
    fn parts(w: &Words, spans: &[Span]) -> Vec<String> {
        let all: Vec<u16> = w.text.encode_utf16().collect();
        spans.iter().map(|s| String::from_utf16(&all[s.0 as usize..(s.0 + s.1) as usize]).unwrap()).collect()
    }

    #[test]
    fn marks_go_and_what_they_marked_is_known() {
        let w = read("# Beres 🎉\nUdah **gw benerin** di `layout.rs`, lihat [catatan](https://x.y/z).\n- satu\n  * dua **tebal**");
        assert_eq!(w.text, "Beres 🎉\nUdah gw benerin di layout.rs, lihat catatan.\n•  satu\n  •  dua tebal");
        assert_eq!(parts(&w, &w.bold), ["Beres 🎉", "gw benerin", "tebal"]);
        assert_eq!(parts(&w, &w.code), ["layout.rs"]);
    }

    #[test]
    fn lines_of_code_are_left_as_they_are() {
        let w = read("Coba:\n```rust\nlet a = **b;\n\tc[0](1)\n```\nudah");
        assert_eq!(w.text, "Coba:\nlet a = **b;\n    c[0](1)\nudah");
        assert_eq!(parts(&w, &w.blocks), ["let a = **b;\n    c[0](1)"]);
        assert!(w.bold.is_empty() && w.code.is_empty());
        assert_eq!(parts(&read("```\nx = 1"), &read("```\nx = 1").blocks), ["x = 1"]);
    }

    #[test]
    fn a_mark_half_written_does_not_flicker_and_a_lone_one_is_text() {
        let w = read("Udah **gw ben");
        assert_eq!((w.text.as_str(), parts(&w, &w.bold)), ("Udah gw ben", vec!["gw ben".to_string()]));
        assert_eq!(read("Udah `lay").text, "Udah lay");
        assert_eq!(read("2 ** 3\nitu 8").text, "2 ** 3\nitu 8");
        assert_eq!(read("a [b] (c)").text, "a [b] (c)");
        assert_eq!(read("").text, "");
        assert_eq!(read("**").text, "");
    }
}
