//! A short name for what the pointer rests on in the panel and the dock.

use std::time::{Duration, Instant};

use super::{panel, State, BUTTON_W, PANEL_H, QUICK_W, SOUND_W};
use super::shell::PINNED;
use crate::canvas::{text_width, Canvas, GLYPH_H};
use crate::ui::{self, Rect};

/// How long the pointer rests before the tip shows.
const REST: Duration = Duration::from_millis(600);

/// What the pointer is resting on: since when, and whether the tip is up.
pub struct Tip {
    at: Rect,
    text: String,
    since: Instant,
    shown: bool,
}

/// The names of the applications the panel and the dock start.
fn app_name(app: &str) -> &'static str {
    match app {
        "files" => "Files",
        "browser" => "Web browser",
        "term" => "Terminal",
        "edit" => "Text editor",
        "store" => "Software",
        "settings" => "Settings",
        "osk" => "On-screen keyboard",
        _ => "",
    }
}

/// Where a tip `w` wide goes for something at `at`: under it at the top of the screen, else
/// above it, and never off the sides.
fn place(at: Rect, w: i32, screen: (i32, i32)) -> Rect {
    let h = GLYPH_H + 10;
    let x = (at.x + (at.w - w) / 2).min(screen.0 - w - 4).max(4);
    let y = if at.y + at.h / 2 < screen.1 / 2 { at.y + at.h + 6 } else { at.y - h - 6 };
    Rect { x, y, w, h }
}

impl State {
    fn tip_at(&self, x: i32, y: i32) -> Option<(Rect, String)> {
        if self.greeting() || self.menu || self.popup.is_some() || self.dragging() || self.drag.is_some() || self.osk_covers(x, y) {
            return None;
        }
        if self.is_modern() {
            let (_, items) = self.dock();
            if let Some(k) = items.iter().position(|r| r.has(x, y)) {
                let name = match PINNED.get(k) {
                    Some(p) => app_name(p.0).to_string(),
                    None => self.windows[*self.tasks().get(k - PINNED.len())?].title.clone(),
                };
                return Some((items[k], name));
            }
        }
        if !self.on_bar(y) {
            return None;
        }
        let top = self.bar_top();
        let area = |from: i32, to: i32| Rect { x: from, y: top, w: to - from, h: PANEL_H };
        let w = self.screen.0;
        let (link, right) = (w - self.link_w(), w - self.right_w());
        if x >= self.clock_x() && x < self.clock_x() + super::CLOCK_W {
            let (year, month, day) = panel::today();
            return Some((area(self.clock_x(), self.clock_x() + super::CLOCK_W), format!("{:04}-{:02}-{:02}", year, month, day)));
        }
        if x >= self.bell_x() && x < self.clock_x() {
            return Some((area(self.bell_x(), self.clock_x()), "Notifications".into()));
        }
        if !self.is_modern() && x >= w - super::CORNER {
            return Some((area(w - super::CORNER, w), "Show desktop".into()));
        }
        if x >= link - 6 && x < w {
            return Some((area(link - 6, link + 60), self.network_tip()));
        }
        if x >= link - SOUND_W - 6 && x < link - 6 {
            let text = match panel::volume() {
                Some((_, true)) => "Sound muted".into(),
                Some((level, false)) => format!("Volume {}%", level),
                None => "No sound device".into(),
            };
            return Some((area(link - SOUND_W - 6, link - 6), text));
        }
        if self.bluetooth.is_some() && x >= right - 6 && x < right + panel::BT_W {
            let on = self.bluetooth == Some(true);
            return Some((area(right - 6, right + panel::BT_W), format!("Bluetooth {}", if on { "on" } else { "off" })));
        }
        if let Some((level, charging)) = self.battery.filter(|_| x >= right - 6 && x < link - SOUND_W - 6) {
            return Some((area(right - 6, link - SOUND_W - 6), format!("Battery {}%{}", level, if charging { ", charging" } else { "" })));
        }
        if self.is_modern() || x < self.start_w() {
            return None;
        }
        if x < self.tasks_left() {
            let k = (x - BUTTON_W - 8) / QUICK_W;
            let from = BUTTON_W + 8 + k * QUICK_W;
            let app = self.pins.list.get(k as usize)?.first()?;
            return Some((area(from, from + QUICK_W), app_name(app).into()));
        }
        let k = (x - self.tasks_left()) / self.task_width().max(1);
        let &i = self.tasks().get(k as usize)?;
        let from = self.tasks_left() + k * self.task_width();
        Some((area(from, from + self.task_width()), self.windows[i].title.clone()))
    }

    fn network_tip(&self) -> String {
        let signal = self.signal.map_or(String::new(), |s| format!(", {} dBm", s));
        match panel::wifi_name() {
            Some(name) if self.link == panel::Link::Wifi => format!("WiFi {}{}", name, signal),
            _ => self.link.label().to_string(),
        }
    }

    /// Follow what the pointer rests on; to be called each time round the loop.
    pub(super) fn tip_tick(&mut self) {
        let (x, y) = self.pointer;
        // Only looked up when it changes: some tips ask another program.
        match &mut self.tip {
            Some(t) if t.at.has(x, y) && self.popup.is_none() && !self.menu && self.drag.is_none() && !self.screen_locked => {
                if !t.shown && t.since.elapsed() >= REST {
                    (t.shown, self.dirty) = (true, true);
                }
            }
            _ => {
                self.dirty |= self.tip.take().is_some_and(|t| t.shown);
                if !self.screen_locked {
                    self.tip = self.tip_at(x, y).map(|(at, text)| Tip { at, text, since: Instant::now(), shown: false });
                }
            }
        }
    }

    /// A press answers what the tip was for: none again until the pointer has left.
    pub(super) fn tip_dismiss(&mut self) {
        if let Some(t) = &mut self.tip {
            t.text.clear();
            t.shown = true;
        }
    }

    /// Milliseconds until a tip is due, for the loop to wake then.
    pub(super) fn tip_wait(&self) -> Option<i32> {
        let t = self.tip.as_ref().filter(|t| !t.shown)?;
        Some((REST.saturating_sub(t.since.elapsed()).as_millis() as i32).max(1))
    }

    pub(super) fn draw_tip(&self, c: &mut Canvas) {
        let Some(t) = self.tip.as_ref().filter(|t| t.shown && !t.text.is_empty()) else { return };
        let text = ui::clip(&t.text, 48);
        let r = place(t.at, text_width(&text) + 16, self.screen);
        c.shadow(r.x, r.y, r.w, r.h, 6);
        c.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, 6, ui::BORDER);
        c.round(r.x, r.y, r.w, r.h, 5, 0x1e1e1e);
        c.text(r.x + 8, r.y + 5, &text, 0xeeeeee);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tips_stay_on_the_screen() {
        let screen = (1280, 800);
        let low = place(Rect { x: 1250, y: 767, w: 30, h: 33 }, 100, screen);
        assert_eq!((low.x, low.y), (1176, 767 - low.h - 6));
        let high = place(Rect { x: 0, y: 0, w: 30, h: 32 }, 100, screen);
        assert_eq!((high.x, high.y), (4, 38));
    }
}
