//! Input methods and virtual keyboards for outside applications.
//!
//! `osk.rs` answers `zwp_text_input_v3` (applications say where their text field is and
//! take text from us). This file adds the other side, `zwp_input_method_v2`, so that an input
//! method program (fcitx5, ibus, a dead-key or Compose engine, a handwriting program) can
//! work with Chromium, Firefox, VS Code and GTK/Qt applications: it is told when a field is
//! active (with its surrounding text and purpose), it gets the physical keys through a
//! keyboard grab, and what it composes goes back to the field as preedit and committed text.
//! `zwp_virtual_keyboard_v1` lets that program (or an on-screen keyboard) hand keys it did
//! not use on to the focused application.
//!
//! One input method at a time; a second one is told it is unavailable. Not done: the popup
//! surface (candidate window) is accepted but never shown.

use std::os::fd::AsFd;
use std::sync::Mutex;

use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3 as text_input;
use wayland_protocols_misc::zwp_input_method_v2::server::{
    zwp_input_method_keyboard_grab_v2 as grab_obj, zwp_input_method_manager_v2 as manager, zwp_input_method_v2 as method,
    zwp_input_popup_surface_v2 as popup,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{zwp_virtual_keyboard_manager_v1 as vk_manager, zwp_virtual_keyboard_v1 as vk};
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_keyboard;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use super::globals::keymap_file;
use super::osk::Field;
use super::State;

/// What the input method program has said since its last `commit`.
#[derive(Default, Debug, PartialEq)]
pub struct Pending {
    pub commit: Option<String>,
    pub preedit: Option<(String, i32, i32)>,
    pub delete: (u32, u32),
}

#[derive(Default)]
pub struct Ime {
    method: Option<method::ZwpInputMethodV2>,
    grab: Option<grab_obj::ZwpInputMethodKeyboardGrabV2>,
    /// The text input the method was last told is active.
    active: Option<text_input::ZwpTextInputV3>,
    /// How many `done` events were sent: the serial the method answers with.
    done: u32,
}

pub fn globals(dh: &DisplayHandle) {
    dh.create_global::<State, manager::ZwpInputMethodManagerV2, _>(1, ());
    dh.create_global::<State, vk_manager::ZwpVirtualKeyboardManagerV1, _>(1, ());
}

impl Pending {
    /// The events for the text input, in the order the protocol wants them: preedit,
    /// commit, delete. Nothing said means an empty preedit (the composition ended).
    pub fn take(&mut self) -> (Option<(String, i32, i32)>, Option<String>, (u32, u32)) {
        (self.preedit.take(), self.commit.take(), std::mem::take(&mut self.delete))
    }
}

impl State {
    /// The enabled text input of the focused client, if any.
    fn ime_field(&self) -> Option<text_input::ZwpTextInputV3> {
        let f = self.focus.as_ref().filter(|s| s.is_alive())?;
        self.osk_inputs().iter().filter(|t| t.is_alive() && t.id().same_client_as(&f.id())).find(|t| t.data::<Mutex<Field>>().and_then(|d| d.lock().ok()).is_some_and(|d| d.enabled)).cloned()
    }

    /// Keep the input method in step with the focused text field: activate it for a field,
    /// tell it again when the field's text or purpose changed, deactivate it when the field goes.
    pub(super) fn ime_sync(&mut self) {
        let Some(m) = self.ext.ime.method.clone().filter(|m| m.is_alive()) else {
            self.ext.ime = Ime::default();
            return;
        };
        let want = self.ime_field();
        let ime = &mut self.ext.ime;
        // The field it was told about is gone, or another one has the keyboard.
        if ime.active.as_ref().is_some_and(|old| Some(old) != want.as_ref()) {
            ime.active = None;
            ime.done = ime.done.wrapping_add(1);
            m.deactivate();
            m.done();
        }
        let Some(t) = want else {
            ime.active = None;
            return;
        };
        let fresh = ime.active.as_ref() != Some(&t);
        let Some(Ok(mut f)) = t.data::<Mutex<Field>>().map(|d| d.lock()) else { return };
        if !fresh && !std::mem::take(&mut f.ime_changed) {
            return;
        }
        f.ime_changed = false;
        if fresh {
            m.activate();
        }
        let (text, cursor, anchor) = f.surrounding.clone().unwrap_or_default();
        m.surrounding_text(text, cursor.max(0) as u32, anchor.max(0) as u32);
        if let Ok(c) = text_input::ChangeCause::try_from(f.cause) {
            m.text_change_cause(c);
        }
        let purpose = text_input::ContentPurpose::try_from(f.purpose_raw()).unwrap_or(text_input::ContentPurpose::Normal);
        m.content_type(text_input::ContentHint::from_bits_truncate(f.hint), purpose);
        drop(f);
        ime.done = ime.done.wrapping_add(1);
        m.done();
        ime.active = Some(t);
    }

    /// A physical key while an input method is active goes to it first; true when it took it.
    pub(super) fn ime_key(&mut self, code: u32, down: bool, mods_changed: bool) -> bool {
        let ime = &self.ext.ime;
        let (Some(g), Some(_)) = (ime.grab.clone().filter(|g| g.is_alive()), ime.active.as_ref().filter(|t| t.is_alive())) else { return false };
        let (serial, time) = (self.serial(), self.time());
        if mods_changed {
            g.modifiers(serial, self.mods, 0, self.locked, 0);
        }
        let state = if down { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
        g.key(serial, time, code, state);
        true
    }

    /// A key from a virtual keyboard goes to the focused application as it is.
    fn virtual_key(&mut self, time: u32, code: u32, state: wl_keyboard::KeyState) {
        let serial = self.serial();
        let Some(s) = self.focus.as_ref().filter(|s| s.is_alive()) else { return };
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&s.id())) {
            k.key(serial, time, code, state);
        }
    }

    fn virtual_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let serial = self.serial();
        let Some(s) = self.focus.as_ref().filter(|s| s.is_alive()) else { return };
        for k in self.keyboards.iter().filter(|k| k.id().same_client_as(&s.id())) {
            k.modifiers(serial, depressed, latched, locked, group);
        }
    }

    /// The input method committed: pass preedit, text and deletion to the active field.
    fn ime_commit(&mut self, pending: &mut Pending) {
        let Some(t) = self.ext.ime.active.clone().filter(|t| t.is_alive()) else {
            pending.take();
            return;
        };
        let (preedit, commit, (before, after)) = pending.take();
        let serial = t.data::<Mutex<Field>>().and_then(|d| d.lock().ok()).map(|d| d.commits).unwrap_or(0);
        match preedit {
            Some((text, begin, end)) => t.preedit_string(Some(text), begin, end),
            None => t.preedit_string(None, 0, 0),
        }
        t.commit_string(commit);
        if before != 0 || after != 0 {
            t.delete_surrounding_text(before, after);
        }
        t.done(serial);
    }
}

impl GlobalDispatch<manager::ZwpInputMethodManagerV2, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<manager::ZwpInputMethodManagerV2>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(new, ());
    }
}

impl Dispatch<manager::ZwpInputMethodManagerV2, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &manager::ZwpInputMethodManagerV2, request: manager::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let manager::Request::GetInputMethod { input_method, .. } = request {
            let m = init.init(input_method, Mutex::new(Pending::default()));
            if state.ext.ime.method.as_ref().is_some_and(|o| o.is_alive()) {
                m.unavailable();
            } else {
                state.ext.ime = Ime { method: Some(m), ..Ime::default() };
                state.ime_sync();
            }
        }
    }
}

impl Dispatch<method::ZwpInputMethodV2, Mutex<Pending>> for State {
    fn request(state: &mut Self, _: &Client, m: &method::ZwpInputMethodV2, request: method::Request, data: &Mutex<Pending>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        use method::Request as R;
        match request {
            R::CommitString { text } => {
                if let Ok(mut p) = data.lock() {
                    p.commit = Some(text);
                }
            }
            R::SetPreeditString { text, cursor_begin, cursor_end } => {
                if let Ok(mut p) = data.lock() {
                    p.preedit = Some((text, cursor_begin, cursor_end));
                }
            }
            R::DeleteSurroundingText { before_length, after_length } => {
                if let Ok(mut p) = data.lock() {
                    p.delete = (before_length, after_length);
                }
            }
            R::Commit { .. } => {
                let mut pending = data.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
                state.ime_commit(&mut pending);
            }
            R::GetInputPopupSurface { id, .. } => {
                init.init(id, ());
            }
            R::GrabKeyboard { keyboard } => {
                let g = init.init(keyboard, ());
                if state.ext.ime.method.as_ref() == Some(m) && !state.ext.ime.grab.as_ref().is_some_and(|o| o.is_alive()) {
                    if let Ok(fd) = keymap_file() {
                        g.keymap(wl_keyboard::KeymapFormat::XkbV1, fd.as_fd(), super::KEYMAP.len() as u32 + 1);
                    }
                    g.repeat_info(30, 400);
                    state.ext.ime.grab = Some(g);
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, m: &method::ZwpInputMethodV2, _: &Mutex<Pending>) {
        if state.ext.ime.method.as_ref() == Some(m) {
            state.ext.ime = Ime::default();
        }
    }
}

impl Dispatch<grab_obj::ZwpInputMethodKeyboardGrabV2, ()> for State {
    fn request(state: &mut Self, _: &Client, g: &grab_obj::ZwpInputMethodKeyboardGrabV2, _: grab_obj::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        // `release`: keys go to the application again.
        if state.ext.ime.grab.as_ref() == Some(g) {
            state.ext.ime.grab = None;
        }
    }
}

impl Dispatch<popup::ZwpInputPopupSurfaceV2, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &popup::ZwpInputPopupSurfaceV2, _: popup::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl GlobalDispatch<vk_manager::ZwpVirtualKeyboardManagerV1, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<vk_manager::ZwpVirtualKeyboardManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(new, ());
    }
}

impl Dispatch<vk_manager::ZwpVirtualKeyboardManagerV1, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &vk_manager::ZwpVirtualKeyboardManagerV1, request: vk_manager::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let vk_manager::Request::CreateVirtualKeyboard { id, .. } = request {
            init.init(id, ());
        }
    }
}

impl Dispatch<vk::ZwpVirtualKeyboardV1, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &vk::ZwpVirtualKeyboardV1, request: vk::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        match request {
            // The keys use the keymap we hand out to everybody; another one is ignored.
            vk::Request::Key { time, key, state: s } => {
                let st = if s == wl_keyboard::KeyState::Pressed as u32 { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
                state.virtual_key(time, key, st);
            }
            vk::Request::Modifiers { mods_depressed, mods_latched, mods_locked, group } => state.virtual_modifiers(mods_depressed, mods_latched, mods_locked, group),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_hands_over_each_thing_once_and_starts_empty() {
        let mut p = Pending { commit: Some("é".into()), preedit: Some(("e'".into(), 0, 2)), delete: (1, 0) };
        let (pre, c, d) = p.take();
        assert_eq!((pre, c, d), (Some(("e'".to_string(), 0, 2)), Some("é".to_string()), (1, 0)));
        assert_eq!(p, Pending::default(), "the next commit starts from nothing: an empty preedit ends the composition");
    }
}
