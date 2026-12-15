//! "Sign in to this Wi-Fi network": the WiFi daemon leaves the sign-in page's address in
//! a file while a network holds the connection back.

use std::time::{Duration, Instant};

use super::State;
use crate::canvas::{text_width, Canvas};
use crate::ui::{self, Rect};

const FILE: &str = "/run/wifi.portal";
const TEXT: &str = "Sign in to this Wi-Fi network";

#[derive(Default)]
pub struct Portal {
    url: Option<String>,
    looked: Option<Instant>,
    /// The page put aside with the cross: not shown again until it changes.
    dismissed: Option<String>,
}

/// The address comes from the network being joined, so nothing but a web page's passes.
fn page(text: &str) -> Option<String> {
    let url = text.trim();
    let web = url.starts_with("http://") || url.starts_with("https://");
    (web && url.len() < 2000 && url.chars().all(|c| c.is_ascii_graphic())).then(|| url.to_string())
}

impl State {
    pub(super) fn portal_tick(&mut self) {
        let portal = &mut self.ext.portal;
        if portal.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        portal.looked = Some(Instant::now());
        let url = std::fs::read_to_string(FILE).ok().and_then(|t| page(&t));
        if portal.url != url {
            portal.url = url;
            self.dirty = true;
        }
    }

    /// Where the notice is, below the toasts; `None` when there is none to show.
    fn portal_rect(&self) -> Option<Rect> {
        let portal = &self.ext.portal;
        if portal.url.is_none() || portal.url == portal.dismissed || self.greeting() || self.fullscreen().is_some() {
            return None;
        }
        let width = text_width(TEXT) + 56;
        Some(Rect { x: self.screen.0 - width - 12, y: self.top_inset() + 12 + self.notes.len() as i32 * 44, w: width, h: 36 })
    }

    /// Whether the Wi-Fi sign-in notice is on the screen now.
    pub(super) fn portal_shown(&self) -> bool {
        self.portal_rect().is_some()
    }

    pub(super) fn portal_click(&mut self, x: i32, y: i32) -> bool {
        let Some(r) = self.portal_rect().filter(|r| r.has(x, y)) else { return false };
        let Some(url) = self.ext.portal.url.clone() else { return false };
        self.ext.portal.dismissed = Some(url.clone());
        if x < r.x + r.w - 30 {
            self.launch(&["browser", &url]);
        }
        self.dirty = true;
        true
    }

    pub(super) fn draw_portal(&self, c: &mut Canvas) {
        let Some(r) = self.portal_rect() else { return };
        c.shadow(r.x, r.y, r.w, r.h, 8);
        c.round(r.x, r.y, r.w, r.h, 8, ui::SELECT);
        c.text(r.x + 14, r.y + 10, TEXT, ui::TEXT);
        c.text(r.x + r.w - 22, r.y + 10, "×", ui::TEXT);
        ui::spot(r, ui::Cursor::Hand);
    }
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn only_web_addresses_are_opened() {
        assert_eq!(page("http://login.hotel/x?a=1\n"), Some("http://login.hotel/x?a=1".into()));
        for bad in ["", "install", "file:///etc/passwd", "javascript:alert(1)", "http://a b", "http://a\u{1b}[1m", "--help"] {
            assert_eq!(page(bad), None, "{:?}", bad);
        }
    }
}
