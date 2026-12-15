//! Quick Look: Space shows what the chosen file holds, over the window.

use std::fs;
use std::io::Read;
use std::path::Path;

use moolux_picture::{decode, fit, Picture};

use crate::app::App;
use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::pdf::PdfViewer;
use crate::ui::{self, Rect};

const HEAD: i32 = 30;
/// Read of a text file, and no more.
const TEXT: u64 = 16 * 1024;
/// A PDF larger than this is not opened just to look at it.
const PDF: u64 = 20 << 20;

enum Content {
    Picture(Picture),
    Text(Vec<String>),
    /// The first page, as pixels.
    Page(Vec<u32>, i32, i32),
    Note(String),
}

pub struct Preview {
    title: String,
    content: Content,
}

/// The first lines, when the file looks like text.
fn text(path: &Path) -> Option<Vec<String>> {
    let mut head = Vec::new();
    fs::File::open(path).ok()?.take(TEXT).read_to_end(&mut head).ok()?;
    if head.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&head).lines().take(100).map(|l| l.chars().take(400).map(|c| if c.is_control() { ' ' } else { c }).collect()).collect())
}

/// What an archive holds, one path a line, for as many lines as are shown.
fn archive(path: &Path) -> Option<Vec<String>> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut cmd = if super::is_zip(path) {
        let mut c = Command::new("/bin/unzip");
        c.arg("-Z1").arg(path);
        c
    } else {
        let mut c = Command::new("/bin/tar");
        c.arg("-tf").arg(path);
        c
    };
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn().ok()?;
    let lines: Vec<String> = BufReader::new(child.stdout.take()?).lines().map_while(Result::ok).take(100).collect();
    // Past the lines that are shown it is not read on.
    let _ = child.kill();
    let _ = child.wait();
    (!lines.is_empty()).then_some(lines)
}

/// The first page as the document viewer draws it, without that window's toolbar.
fn page(path: &Path, w: i32, h: i32) -> Content {
    const BAR: i32 = 40;
    let mut viewer = PdfViewer::new(path.to_str());
    let mut px = vec![0u32; (w * (h + BAR)) as usize];
    viewer.resize(w, h + BAR);
    viewer.draw(&mut Canvas { px: &mut px, w, h: h + BAR });
    ui::forget_spots();
    px.drain(..(w * BAR) as usize);
    Content::Page(px, w, h)
}

impl Preview {
    /// `room` is the size of the window the preview lies over.
    pub fn new(path: &Path, size: String, room: (i32, i32)) -> Preview {
        let (w, h) = ((room.0 - 80).max(100), (room.1 - 80 - HEAD).max(60));
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let title = format!("{}   {}", name, size);
        let meta = fs::metadata(path);
        let content = match meta {
            // Only ordinary files: reading a device or pipe could hang.
            Ok(m) if !m.is_file() => Content::Note(if m.is_dir() { "A folder".into() } else { "Not an ordinary file".into() }),
            Err(e) => Content::Note(e.to_string()),
            Ok(_) if moolux_picture::is_image(&name) => match decode(&path.to_string_lossy()) {
                Ok(p) if p.width <= w as usize && p.height <= h as usize => Content::Picture(p),
                Ok(p) => Content::Picture(fit(&p, w as usize, h as usize)),
                Err(e) => Content::Note(e),
            },
            Ok(m) if crate::pdf::is_pdf(&name) && m.len() <= PDF => page(path, w, h),
            Ok(_) if super::kind_of(&name, false) == super::Kind::Archive => archive(path).map_or_else(|| Content::Note("The archive cannot be listed".into()), Content::Text),
            Ok(_) => text(path).map_or_else(|| Content::Note("No preview for this kind of file".into()), Content::Text),
        };
        Preview { title, content }
    }

    pub fn draw(&self, c: &mut Canvas) {
        let (w, h) = ((c.w - 80).max(100), (c.h - 80 - HEAD).max(60));
        let r = Rect { x: (c.w - w) / 2, y: (c.h - h - HEAD) / 2, w, h: h + HEAD };
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 9, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 8, ui::BACK);
        let room = ((w - 20) / glyph_w()).max(1) as usize;
        c.text(r.x + 10, r.y + 7, &ui::clip(&self.title, room), ui::TEXT);
        let top = r.y + HEAD;
        match &self.content {
            Content::Picture(p) => {
                let (pw, ph) = (p.width as i32, p.height as i32);
                let (x0, y0) = (r.x + (w - pw) / 2, top + (h - ph) / 2);
                for y in 0..ph.min(h) {
                    for x in 0..pw.min(w) {
                        let at = ((y * pw + x) * 3) as usize;
                        c.fill(x0 + x, y0 + y, 1, 1, (p.rgb[at] as u32) << 16 | (p.rgb[at + 1] as u32) << 8 | p.rgb[at + 2] as u32);
                    }
                }
            }
            Content::Text(lines) => {
                c.fill(r.x + 4, top, w - 8, h - 4, ui::FIELD);
                for (i, line) in lines.iter().take(((h - 12) / GLYPH_H).max(0) as usize).enumerate() {
                    c.mono(r.x + 10, top + 4 + i as i32 * GLYPH_H, &ui::clip(line, room), ui::TEXT);
                }
            }
            Content::Page(px, pw, ph) => {
                for y in 0..(*ph).min(h - 4) {
                    for x in 4..(*pw).min(w - 4) {
                        c.fill(r.x + x, top + y, 1, 1, px[(y * pw + x) as usize]);
                    }
                }
            }
            Content::Note(note) => c.text(r.x + 10, top + 10, &ui::clip(note, room), ui::DIM),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_shown_and_binary_is_not() {
        let at = std::env::temp_dir().join(format!("desk-look-{}", std::process::id()));
        fs::write(&at, "one\ntwo\tx\n").unwrap();
        assert_eq!(text(&at), Some(vec!["one".into(), "two x".into()]));
        fs::write(&at, [1u8, 0, 2]).unwrap();
        assert_eq!(text(&at), None);
        let look = Preview::new(&at, "3 bytes".into(), (600, 400));
        assert!(matches!(look.content, Content::Note(_)));
        let _ = fs::remove_file(&at);
    }
}
