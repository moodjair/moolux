//! "Welcome to MooLux": the first-boot wizard, shown once to each user after the first
//! login. Language (Bahasa Indonesia or English), keyboard, WiFi, desktop layout and theme,
//! then "Try MooLux" or "Install MooLux". Every answer is an ordinary setting.

use std::fs;

use crate::app::{App, Press};
use crate::canvas::{glyph_w, Canvas, GLYPH_H};
use crate::i18n::{self, Lang};
use crate::ipc;
use crate::settings::save_setting;
use crate::ui::{self, Rect};
use crate::{keys, theme};

const W: i32 = 560;
const H: i32 = 380;
const PAGES: [&str; 5] = ["page.language", "page.keyboard", "page.wifi", "page.look", "page.start"];

/// The setting that says the wizard has been shown to this user.
pub const DONE: &str = "welcome";

/// Whether the wizard still has to be shown, given the value of the `welcome` setting.
pub fn needed(value: Option<&str>) -> bool {
    value != Some("done")
}

#[derive(Clone, PartialEq)]
enum Do {
    Language(Lang),
    Keyboard(&'static str),
    Layout(&'static str),
    Theme(&'static str),
    Network,
    Next,
    Back,
    Try,
    Install,
    Browser,
}

enum Widget {
    Text(String, u32),
    Button(String, Do, u32),
}

pub struct Welcome {
    page: usize,
    lang: Lang,
    keyboard: String,
    layout: String,
    theme: String,
    wifi: String,
    live: bool,
    message: String,
    finished: bool,
}

fn read(key: &str) -> String {
    let text = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).unwrap_or_default();
    text.lines().find_map(|l| l.split_once('=').filter(|p| p.0 == key).map(|p| p.1.to_string())).unwrap_or_default()
}

impl Welcome {
    pub fn new() -> Welcome {
        let text = fs::read_to_string(format!("{}/.desk.conf", std::env::var("HOME").unwrap_or_default())).unwrap_or_default();
        Welcome {
            page: 0,
            lang: i18n::from_settings(&text),
            keyboard: read("keyboard"),
            layout: read("layout"),
            theme: read("theme"),
            wifi: String::new(),
            live: crate::installer::live(),
            message: String::new(),
            finished: false,
        }
    }

    fn t(&self, key: &str) -> String {
        i18n::tr(self.lang, key).to_string()
    }

    fn widgets(&self) -> Vec<(Rect, Widget)> {
        let mut out = Vec::new();
        let width = W - 32;
        let text = |out: &mut Vec<(Rect, Widget)>, y: i32, t: &str, colour: u32| out.push((Rect { x: 16, y, w: width, h: GLYPH_H }, Widget::Text(t.into(), colour)));
        let choice = |out: &mut Vec<(Rect, Widget)>, i: i32, x: i32, y: i32, w: i32, label: String, what: Do, on: bool| {
            let _ = i;
            out.push((Rect { x, y, w, h: 28 }, Widget::Button(label, what, if on { ui::ACCENT } else { ui::BUTTON })));
        };
        let nav_y = H - 64;
        match self.page {
            0 => {
                text(&mut out, 16, &self.t("welcome.title"), ui::TEXT);
                text(&mut out, 36, &self.t("welcome.intro"), ui::DIM);
                text(&mut out, 76, &self.t("language.ask"), ui::TEXT);
                choice(&mut out, 0, 16, 104, 240, "Bahasa Indonesia".into(), Do::Language(Lang::Id), self.lang == Lang::Id);
                choice(&mut out, 1, 16, 142, 240, "English".into(), Do::Language(Lang::En), self.lang == Lang::En);
            }
            1 => {
                text(&mut out, 16, &self.t("keyboard.ask"), ui::TEXT);
                let now = if self.keyboard.is_empty() { "us" } else { self.keyboard.as_str() };
                for (i, name) in keys::LAYOUTS.iter().enumerate() {
                    choice(&mut out, i as i32, 16, 52 + i as i32 * 38, 240, name.to_string(), Do::Keyboard(name), now == *name);
                }
            }
            2 => {
                text(&mut out, 16, &self.t("wifi.ask"), ui::TEXT);
                text(&mut out, 40, &self.t("wifi.hint"), ui::DIM);
                let status = if self.wifi.is_empty() { self.t("wifi.none") } else { self.wifi.clone() };
                text(&mut out, 84, &format!("{}: {}", self.t("wifi.now"), status), ui::NOTE);
                choice(&mut out, 0, 16, 116, 240, self.t("wifi.choose"), Do::Network, false);
            }
            3 => {
                text(&mut out, 16, &self.t("look.layout"), ui::TEXT);
                let modern = self.layout == "modern";
                choice(&mut out, 0, 16, 40, 200, self.t("look.classic"), Do::Layout("classic"), !modern);
                choice(&mut out, 1, 228, 40, 200, self.t("look.modern"), Do::Layout("modern"), modern);
                text(&mut out, 100, &self.t("look.theme"), ui::TEXT);
                let light = self.theme == "light";
                choice(&mut out, 2, 16, 124, 200, self.t("look.dark"), Do::Theme("dark"), !light);
                choice(&mut out, 3, 228, 124, 200, self.t("look.light"), Do::Theme("light"), light);
            }
            _ => {
                text(&mut out, 16, &self.t("start.ask"), ui::TEXT);
                // An installed system has nothing to try or install: it is simply begun.
                let (first, hint) = if self.live { ("start.try", "start.try.hint") } else { ("start.done", "start.done.hint") };
                choice(&mut out, 0, 16, 52, 280, self.t(first), Do::Try, true);
                text(&mut out, 84, &self.t(hint), ui::DIM);
                if self.live {
                    choice(&mut out, 1, 16, 124, 280, self.t("start.install"), Do::Install, false);
                    text(&mut out, 156, &self.t("start.install.hint"), ui::DIM);
                }
                let y = if self.live { 196 } else { 124 };
                choice(&mut out, 2, 16, y, 280, self.t("start.browser"), Do::Browser, false);
                text(&mut out, y + 32, &self.t("start.browser.hint"), ui::DIM);
            }
        }
        if self.page > 0 {
            out.push((Rect { x: 16, y: nav_y, w: 110, h: 24 }, Widget::Button(self.t("nav.back"), Do::Back, ui::BUTTON)));
        }
        if self.page < PAGES.len() - 1 {
            out.push((Rect { x: W - 126, y: nav_y, w: 110, h: 24 }, Widget::Button(self.t("nav.next"), Do::Next, ui::ACCENT)));
        }
        out
    }

    fn save(&mut self, key: &str, value: &str) {
        if let Err(e) = save_setting(key, value) {
            self.message = e;
        }
    }

    fn finish(&mut self) {
        self.save(DONE, "done");
        self.finished = true;
    }

    fn act(&mut self, what: Do) {
        self.message.clear();
        match what {
            Do::Language(l) => {
                self.lang = l;
                self.save("lang", l.code());
            }
            Do::Keyboard(name) => {
                keys::set_layout(name);
                self.keyboard = name.into();
                self.save("keyboard", name);
            }
            Do::Layout(name) => {
                self.layout = name.into();
                self.save("layout", name);
            }
            Do::Theme(name) => {
                self.theme = name.into();
                self.save("theme", name);
                theme::follow_settings();
            }
            Do::Network => {
                if let Err(e) = ipc::open(&["network"]) {
                    self.message = e;
                }
            }
            Do::Next => {
                self.page = (self.page + 1).min(PAGES.len() - 1);
                if self.page == 2 {
                    self.wifi = crate::installer::wifi_status();
                }
            }
            Do::Back => self.page = self.page.saturating_sub(1),
            Do::Try => self.finish(),
            Do::Browser => {
                self.finish();
                if let Err(e) = ipc::open(&["store", "chromium"]) {
                    self.message = e;
                }
            }
            Do::Install => {
                self.finish();
                if let Err(e) = ipc::open(&["install"]) {
                    self.message = e;
                }
            }
        }
    }
}

impl App for Welcome {
    fn size(&self) -> (i32, i32) {
        (W, H)
    }

    fn title(&self) -> String {
        self.t("welcome.title")
    }

    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0, 0, W, H, ui::BACK);
        c.fill(0, 0, W, 4, ui::ACCENT);
        let steps: String = PAGES.iter().enumerate().map(|(i, p)| if i == self.page { format!("[{}]", self.t(p)) } else { self.t(p) }).collect::<Vec<_>>().join("  ");
        c.text(16, H - 30 + 2, &steps, ui::DIM);
        for (r, w) in self.widgets() {
            let room = (r.w / glyph_w()).max(0) as usize;
            match w {
                Widget::Text(t, colour) => c.text(r.x, r.y, &ui::clip(&t, room), colour),
                Widget::Button(label, _, colour) => ui::button(c, r, &label, colour),
            }
        }
        c.text(16, H - 96, &ui::clip(&self.message, ((W - 32) / glyph_w()) as usize), ui::NOTE);
    }

    fn key(&mut self, _: Press) {}

    fn click(&mut self, x: i32, y: i32, _: bool) {
        if let Some((_, Widget::Button(_, d, _))) = self.widgets().into_iter().find(|(r, w)| r.has(x, y) && !matches!(w, Widget::Text(..))) {
            self.act(d);
        }
    }

    /// Closing the window counts as "Try MooLux": the wizard is not shown again.
    fn may_close(&mut self) -> bool {
        self.save(DONE, "done");
        true
    }

    fn done(&self) -> bool {
        self.finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wizard_is_shown_until_it_was_finished_once() {
        assert!(needed(None));
        assert!(needed(Some("")));
        assert!(!needed(Some("done")));
    }

    #[test]
    fn every_page_and_button_has_words_in_both_languages() {
        for p in PAGES {
            assert!(i18n::TABLE.iter().any(|e| e.0 == p), "{}", p);
        }
        let mut w = Welcome { page: 0, lang: Lang::Id, keyboard: String::new(), layout: String::new(), theme: String::new(), wifi: String::new(), live: true, message: String::new(), finished: false };
        for lang in [Lang::Id, Lang::En] {
            w.lang = lang;
            for page in 0..PAGES.len() {
                w.page = page;
                for (_, widget) in w.widgets() {
                    let label = match widget {
                        Widget::Text(t, _) => t,
                        Widget::Button(t, ..) => t,
                    };
                    assert!(!label.contains("page.") && !label.contains("start.") && !label.contains("look.") && !label.contains("nav."), "untranslated: {}", label);
                }
            }
        }
        // Only a live system offers to install.
        w.page = 4;
        assert!(w.widgets().iter().any(|(_, x)| matches!(x, Widget::Button(_, Do::Install, _))));
        assert!(w.widgets().iter().any(|(_, x)| matches!(x, Widget::Button(t, Do::Try, _) if t == "Try MooLux")));
        w.live = false;
        let shown = w.widgets();
        assert!(!shown.iter().any(|(_, x)| matches!(x, Widget::Button(_, Do::Install, _))));
        // Installed: no "Try" and no gap where Install was.
        assert!(shown.iter().any(|(_, x)| matches!(x, Widget::Button(t, Do::Try, _) if t == "Start using MooLux")));
        assert!(!shown.iter().any(|(_, x)| matches!(x, Widget::Text(t, _) if t.contains("disks"))));
        assert!(shown.iter().any(|(r, x)| matches!(x, Widget::Button(_, Do::Browser, _)) && r.y < 160 + 52));
    }
}
