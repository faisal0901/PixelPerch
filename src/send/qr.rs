//! A QR code for a short address: bytes, error correction M, versions 1 to 6
//! (up to 106 bytes). Written after ISO/IEC 18004; nothing more is needed here.

/// By version from 1: codewords in all, those for correction in each block,
/// and the blocks, which are all of one length up to version 6.
const SIZES: [(usize, usize, usize); 6] = [(26, 10, 1), (44, 16, 1), (70, 26, 1), (100, 18, 2), (134, 24, 2), (172, 16, 4)];

#[derive(Clone, Debug, PartialEq)]
pub struct Code {
    pub size: usize,
    dark: Vec<bool>,
}

impl Code {
    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x]
    }
}

/// None when `text` is too long.
pub fn encode(text: &str) -> Option<Code> {
    let bytes = text.as_bytes();
    // Four bits say "bytes", eight how many.
    let version = 1 + SIZES.iter().position(|(all, ecc, blocks)| bytes.len() + 2 <= all - ecc * blocks)?;
    let words = codewords(bytes, SIZES[version - 1]);
    let size = 17 + 4 * version;
    let mut g = Grid { size, dark: vec![false; size * size], fixed: vec![false; size * size] };
    g.patterns(version);
    g.data(&words);
    (0..8)
        .map(|mask| {
            let mut m = Grid { size, dark: g.dark.clone(), fixed: g.fixed.clone() };
            m.mask(mask);
            m.format(mask);
            (m.penalty(), m)
        })
        .min_by_key(|(p, _)| *p)
        .map(|(_, m)| Code { size, dark: m.dark })
}

/// The bytes with their correction, in the order they are drawn in.
fn codewords(bytes: &[u8], (all, ecc, blocks): (usize, usize, usize)) -> Vec<u8> {
    let room = all - ecc * blocks;
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |v: u32, n: u32| (0..n).rev().for_each(|i| bits.push(v >> i & 1 == 1));
    put(0b0100, 4);
    put(bytes.len() as u32, 8);
    bytes.iter().for_each(|b| put(u32::from(*b), 8));
    put(0, 4);
    let mut data: Vec<u8> = bits.chunks(8).map(|c| c.iter().enumerate().fold(0, |v, (i, b)| v | u8::from(*b) << (7 - i))).collect();
    data.truncate(room);
    let mut pad = [0xEC, 0x11].into_iter().cycle();
    data.resize_with(room, || pad.next().unwrap_or(0));
    let parts: Vec<&[u8]> = data.chunks(room / blocks).collect();
    let checks: Vec<Vec<u8>> = parts.iter().map(|p| correction(p, ecc)).collect();
    let mixed = (0..room / blocks).flat_map(|i| parts.iter().map(move |p| p[i]));
    mixed.chain((0..ecc).flat_map(|i| checks.iter().map(move |c| c[i]))).collect()
}

fn times(a: u8, b: u8) -> u8 {
    (0..8).rev().fold(0u8, |z, i| (z << 1) ^ ((z >> 7) * 0x1D) ^ ((b >> i & 1) * a))
}

/// Reed-Solomon: what is left of `data` divided by a polynomial of degree `n`.
fn correction(data: &[u8], n: usize) -> Vec<u8> {
    let mut by = vec![0u8; n];
    by[n - 1] = 1;
    let mut root = 1;
    for _ in 0..n {
        for j in 0..n {
            by[j] = times(by[j], root) ^ by.get(j + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut left = vec![0u8; n];
    for b in data {
        let f = b ^ left.remove(0);
        left.push(0);
        left.iter_mut().zip(&by).for_each(|(l, c)| *l ^= times(*c, f));
    }
    left
}

struct Grid {
    size: usize,
    dark: Vec<bool>,
    /// Part of a pattern: holds no data and is not masked.
    fixed: Vec<bool>,
}

impl Grid {
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y * self.size + x] = dark;
        self.fixed[y * self.size + x] = true;
    }

    fn patterns(&mut self, version: usize) {
        let last = self.size - 1;
        for i in 0..self.size {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        for (cx, cy) in [(3, 3), (last - 3, 3), (3, last - 3)] {
            for (dx, dy) in (-4i32..=4).flat_map(|y| (-4i32..=4).map(move |x| (x, y))) {
                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                if x >= 0 && y >= 0 && x <= last as i32 && y <= last as i32 {
                    let ring = dx.abs().max(dy.abs());
                    self.set(x as usize, y as usize, ring != 2 && ring != 4);
                }
            }
        }
        if version > 1 {
            let c = 4 * version + 10;
            for (dx, dy) in (0..5).flat_map(|y| (0..5).map(move |x| (x, y))) {
                self.set(c - 2 + dx, c - 2 + dy, dx.abs_diff(2).max(dy.abs_diff(2)) != 1);
            }
        }
        // Kept free for what says which mask it is.
        self.format(0);
    }

    fn format(&mut self, mask: u32) {
        // The level M is 00.
        let rest = (0..10).fold(mask, |r, _| (r << 1) ^ ((r >> 9) * 0x537));
        let bits = (mask << 10 | rest) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        let last = self.size - 1;
        (0..6).for_each(|i| self.set(8, i, bit(i)));
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        (9..15).for_each(|i| self.set(14 - i, 8, bit(i)));
        (0..8).for_each(|i| self.set(last - i, 8, bit(i)));
        (8..15).for_each(|i| self.set(8, self.size - 15 + i, bit(i)));
        self.set(8, self.size - 8, true);
    }

    /// Up and down in columns two wide, from the lower right corner.
    fn data(&mut self, words: &[u8]) {
        let mut i = 0;
        let mut right = self.size - 1;
        let mut up = true;
        loop {
            for k in 0..self.size {
                let y = if up { self.size - 1 - k } else { k };
                for x in [right, right - 1] {
                    let at = y * self.size + x;
                    if !self.fixed[at] && i < words.len() * 8 {
                        self.dark[at] = words[i / 8] >> (7 - i % 8) & 1 == 1;
                        i += 1;
                    }
                }
            }
            up = !up;
            right = match right {
                1 => return,
                // The column of the timing pattern holds none.
                8 => 5,
                r => r - 2,
            };
        }
    }

    fn mask(&mut self, mask: u32) {
        for (x, y) in (0..self.size).flat_map(|y| (0..self.size).map(move |x| (x, y))) {
            let turn = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (x / 3 + y / 2) % 2 == 0,
                5 => x * y % 2 + x * y % 3 == 0,
                6 => (x * y % 2 + x * y % 3) % 2 == 0,
                _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
            };
            let at = y * self.size + x;
            self.dark[at] ^= turn && !self.fixed[at];
        }
    }

    /// How hard it is to read: long runs, blocks, and what looks like a corner.
    fn penalty(&self) -> u32 {
        let n = self.size;
        let at = |x: usize, y: usize| self.dark[y * n + x];
        let mut p = 0;
        for line in 0..2 * n {
            let cells: Vec<bool> = (0..n).map(|i| if line < n { at(i, line) } else { at(line - n, i) }).collect();
            p += cells.chunk_by(|a, b| a == b).map(|run| if run.len() >= 5 { run.len() as u32 - 2 } else { 0 }).sum::<u32>();
            const CORNER: [bool; 7] = [true, false, true, true, true, false, true];
            for i in 0..=n - 7 {
                let light = |from: i32| (from..from + 4).all(|k| k < 0 || k >= n as i32 || !cells[k as usize]);
                if cells[i..i + 7] == CORNER && (light(i as i32 - 4) || light(i as i32 + 7)) {
                    p += 40;
                }
            }
        }
        for (x, y) in (0..n - 1).flat_map(|y| (0..n - 1).map(move |x| (x, y))) {
            let c = at(x, y);
            p += u32::from(c == at(x + 1, y) && c == at(x, y + 1) && c == at(x + 1, y + 1)) * 3;
        }
        let dark = self.dark.iter().filter(|d| **d).count() as i32;
        let twentieths = (dark * 20 - (n * n) as i32 * 10).unsigned_abs() / (n * n) as u32;
        p + twentieths * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_grows_with_what_it_says_and_says_no_to_too_much() {
        let size = |n: usize| encode(&"a".repeat(n)).map(|c| c.size);
        assert_eq!([size(14), size(15), size(62), size(63), size(106), size(107)], [Some(21), Some(25), Some(33), Some(37), Some(41), None]);
    }

    /// The example of the standard's annex I, worked out by hand there.
    #[test]
    fn the_correction_is_the_standards() {
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        assert_eq!(correction(&data, 10), [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    #[test]
    fn its_corners_and_lines_are_where_readers_look() {
        let c = encode("http://192.168.1.20:47110/0123456789abcdef0123456789abcdef/").unwrap();
        let n = c.size;
        for (x, y) in [(0, 0), (n - 7, 0), (0, n - 7)] {
            assert!((0..7).all(|i| c.dark(x + i, y) && c.dark(x, y + i) && c.dark(x + i, y + 6) && c.dark(x + 6, y + i)));
            assert!(c.dark(x + 3, y + 3) && !c.dark(x + 1, y + 1));
        }
        assert!((8..n - 8).all(|i| c.dark(i, 6) == (i % 2 == 0) && c.dark(6, i) == (i % 2 == 0)));
    }

    /// As text into NP_SHOTS, for a reader other than ours to read.
    #[test]
    #[ignore = "writes a file"]
    fn write_some() {
        let dir = std::env::var("NP_SHOTS").unwrap();
        for (i, t) in ["hi", "http://10.0.0.7:47110/a/", "http://192.168.100.123:47110/0123456789abcdef0123456789abcdef/", &"x".repeat(80), &"PixelPerch ".repeat(9)].iter().enumerate() {
            let c = encode(t).unwrap();
            let rows: Vec<String> = (0..c.size).map(|y| (0..c.size).map(|x| if c.dark(x, y) { '1' } else { '0' }).collect()).collect();
            std::fs::write(format!("{dir}/qr-{i}.txt"), format!("{t}\n{}", rows.join("\n"))).unwrap();
        }
    }
}
