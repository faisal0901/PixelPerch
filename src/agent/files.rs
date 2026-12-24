//! Files and pictures that go along with a message. Each is copied into a
//! folder of the conversation's own, the only one Claude Code may look into
//! besides the one it works in: the original's folder stays closed to it.

use std::path::{Path, PathBuf};

use super::run::News;
use crate::clipboard::imaging;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;
use crate::render::image::decode_pixels;

/// With one message.
pub const MOST: usize = 10;
const MOST_BYTES: u64 = 30 * 1024 * 1024;
const TOO_LARGE: &str = "lebih dari 30 MB";
/// A small picture of it is at most this many pixels wide or high.
const THUMB_PX: u32 = 128;
/// Claude Code looks at these as pictures.
const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
/// These are pictures too, but only after they were made into a PNG.
const OTHERS: [&str; 3] = ["bmp", "tif", "tiff"];

pub enum Source {
    Path(PathBuf),
    /// An encoded picture, from the clipboard.
    Picture(Vec<u8>),
}

impl Source {
    pub fn name(&self) -> String {
        match self {
            Source::Path(p) => p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
            Source::Picture(_) => "Gambar".into(),
        }
    }
}

/// What became of one of them.
#[derive(Debug)]
pub struct Attached {
    /// The number it was given.
    pub n: u64,
    /// Where the copy is, or why there is none.
    pub copy: Result<PathBuf, String>,
    /// How large it is.
    pub bytes: u64,
    /// Pixels to show, of a picture.
    pub thumb: Option<(u32, u32, Vec<u8>)>,
}

/// The folder of a conversation. It goes with the conversation.
pub struct Bag(PathBuf);

impl Bag {
    pub fn new(root: &Path) -> Bag {
        Bag(root.join(crate::clipboard::panel::now_unix_ms().to_string()))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Bag {
    fn drop(&mut self) {
        empty(&self.0);
    }
}

/// Removes a folder of copies.
pub fn empty(dir: &Path) {
    if dir.exists()
        && let Err(e) = std::fs::remove_dir_all(dir)
    {
        log::debug(&format!("an agent's files are still there: {e}"));
    }
}

/// How a message names a file, so that Claude Code reads it right away.
pub fn mention(file: &Path) -> String {
    format!("@\"{}\"", file.display())
}

fn is_one_of(p: &Path, kinds: &[&str]) -> bool {
    p.extension().is_some_and(|x| kinds.iter().any(|k| x.eq_ignore_ascii_case(k)))
}

/// Copies one into a folder of its own in `dir`, so that it keeps its name.
fn put(dir: &Path, n: u64, source: Source) -> Result<(PathBuf, bool), String> {
    let own = dir.join(n.to_string());
    let unfit = |e: &dyn std::fmt::Display| format!("nggak bisa disalin: {e}");
    let picture = |bytes: &[u8], name: &str| {
        let png = imaging::to_png(bytes).map_err(|_| "gambarnya nggak bisa dibaca".to_string())?;
        if png.len() as u64 > MOST_BYTES {
            return Err(TOO_LARGE.to_string());
        }
        let to = own.join(name).with_extension("png");
        std::fs::create_dir_all(&own).and_then(|_| std::fs::write(&to, png)).map_err(|e| unfit(&e))?;
        Ok((to, true))
    };
    match &source {
        Source::Picture(bytes) => picture(bytes, "gambar.png"),
        Source::Path(p) => {
            let about = std::fs::metadata(p).map_err(|_| "nggak ketemu".to_string())?;
            if about.is_dir() {
                return Err("folder nggak bisa dilampirkan".into());
            }
            if about.len() > MOST_BYTES {
                return Err(TOO_LARGE.into());
            }
            if is_one_of(p, &OTHERS) {
                return picture(&std::fs::read(p).map_err(|e| unfit(&e))?, &source.name());
            }
            // Read and written, not copied: "read-only" would go along, and
            // then the copy could not be removed.
            let to = own.join(source.name());
            std::fs::create_dir_all(&own).and_then(|_| std::fs::read(p)).and_then(|b| std::fs::write(&to, b)).map_err(|e| unfit(&e))?;
            Ok((to, is_one_of(p, &PICTURES)))
        }
    }
}

/// Copies them on a thread of its own; `News::File` tells of each.
pub fn add(dir: PathBuf, sources: Vec<(u64, Source)>, tx: EventSender) {
    net::spawn("agent-files", move || {
        for (n, source) in sources {
            let copy = put(&dir, n, source);
            let thumb = match &copy {
                Ok((file, true)) => std::fs::read(file).ok().and_then(|b| decode_pixels(&b, THUMB_PX).ok()),
                _ => None,
            };
            tx.send(AppEvent::Agent(News::File(Attached { n, bytes: copy.as_ref().ok().and_then(|c| std::fs::metadata(&c.0).ok()).map_or(0, |m| m.len()), copy: copy.map(|c| c.0), thumb })));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pixelperch-agent-files-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_keep_their_names_and_go_with_the_conversation() {
        let d = root("names");
        let from = d.join("catatan saya.txt");
        std::fs::write(&from, "halo").unwrap();
        let bag = Bag::new(&d.join("bags"));
        let a = put(bag.path(), 1, Source::Path(from.clone())).unwrap();
        let b = put(bag.path(), 2, Source::Path(from.clone())).unwrap();
        assert!(a.0 != b.0 && !a.1);
        assert_eq!(a.0.file_name(), from.file_name());
        assert_eq!(std::fs::read_to_string(&b.0).unwrap(), "halo");
        assert_eq!(mention(Path::new(r"C:\a b\c.txt")), r#"@"C:\a b\c.txt""#);
        let copies = bag.path().to_path_buf();
        drop(bag);
        assert!(!copies.exists() && from.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_can_not_go_along_says_why() {
        let d = root("why");
        let why = |p: PathBuf| put(&d.join("bag"), 1, Source::Path(p)).unwrap_err();
        assert!(why(d.clone()).contains("folder"));
        assert!(why(d.join("none.txt")).contains("nggak ketemu"));
        let large = d.join("large.bin");
        std::fs::File::create(&large).unwrap().set_len(MOST_BYTES + 1).unwrap();
        assert_eq!(why(large), TOO_LARGE);
        assert!(put(&d, 1, Source::Picture(b"no picture".to_vec())).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_picture_from_the_clipboard_becomes_a_png() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let d = root("png");
        let bmp = crate::clipboard::watch::bmp_from_dib(&crate::clipboard::watch::dib_from_bgra(4, 2, &[0x40, 0x80, 0xC0, 0xFF].repeat(8))).unwrap();
        let (file, picture) = put(&d, 7, Source::Picture(bmp.clone())).unwrap();
        assert!(picture && imaging::is_png(&std::fs::read(&file).unwrap()));
        assert_eq!(decode_pixels(&std::fs::read(&file).unwrap(), THUMB_PX).unwrap().0, 4);
        // A .bmp file as well: Claude Code would not see it as a picture.
        std::fs::write(d.join("foto.bmp"), bmp).unwrap();
        assert_eq!(put(&d, 8, Source::Path(d.join("foto.bmp"))).unwrap().0.file_name().unwrap(), "foto.png");
        let _ = std::fs::remove_dir_all(d);
    }
}
