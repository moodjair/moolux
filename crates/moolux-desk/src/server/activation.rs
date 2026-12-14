//! Two things applications ask of the desktop: not to lock or darken the screen while
//! they show something (idle inhibit, as video players do), and to bring a window forward
//! (activation, as when a link is opened in a browser already running).

use std::io::Read;

use wayland_protocols::wp::idle_inhibit::zv1::server::{zwp_idle_inhibit_manager_v1 as manager, zwp_idle_inhibitor_v1 as inhibitor};
use wayland_protocols::xdg::activation::v1::server::{xdg_activation_token_v1 as token, xdg_activation_v1 as activation};
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_surface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use super::State;

/// How many unused tokens are remembered.
const TOKENS: usize = 32;

#[derive(Default)]
pub struct Activation {
    inhibitors: Vec<(inhibitor::ZwpIdleInhibitorV1, wl_surface::WlSurface)>,
    tokens: Vec<String>,
}

pub fn global(dh: &DisplayHandle) {
    dh.create_global::<State, manager::ZwpIdleInhibitManagerV1, _>(1, ());
    dh.create_global::<State, activation::XdgActivationV1, _>(1, ());
}

/// A token nobody can guess.
fn secret() -> Option<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).ok()?;
    Some(bytes.iter().map(|b| format!("{:02x}", b)).collect())
}

impl State {
    /// Whether the screen is to stay as it is: asked for by hand, or by an application
    /// with a window in view.
    pub(super) fn kept_awake(&self) -> bool {
        let current = self.ext.desks.current;
        self.awake
            || self.ext.activation.inhibitors.iter().any(|(i, s)| {
                i.is_alive() && s.is_alive() && self.windows.iter().any(|w| !w.minimized && w.desk == current && w.surface.id().same_client_as(&s.id()))
            })
    }
}

impl GlobalDispatch<manager::ZwpIdleInhibitManagerV1, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<manager::ZwpIdleInhibitManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(new, ());
    }
}

impl Dispatch<manager::ZwpIdleInhibitManagerV1, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &manager::ZwpIdleInhibitManagerV1, request: manager::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let manager::Request::CreateInhibitor { id, surface } = request {
            let i = init.init(id, ());
            state.ext.activation.inhibitors.push((i, surface));
        }
    }
}

impl Dispatch<inhibitor::ZwpIdleInhibitorV1, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &inhibitor::ZwpIdleInhibitorV1, _: inhibitor::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}

    fn destroyed(state: &mut Self, _: ClientId, gone: &inhibitor::ZwpIdleInhibitorV1, _: &()) {
        state.ext.activation.inhibitors.retain(|(i, _)| i != gone);
    }
}

impl GlobalDispatch<activation::XdgActivationV1, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<activation::XdgActivationV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(new, ());
    }
}

impl Dispatch<activation::XdgActivationV1, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &activation::XdgActivationV1, request: activation::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            activation::Request::GetActivationToken { id } => {
                init.init(id, ());
            }
            activation::Request::Activate { token, surface } => {
                let known = &mut state.ext.activation.tokens;
                let Some(at) = known.iter().position(|t| *t == token) else { return };
                known.remove(at);
                // Nothing comes forward over the lock.
                if state.screen_locked || state.greeting() {
                    return;
                }
                if let Some(i) = state.windows.iter().position(|w| w.surface == surface) {
                    state.activate(i);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<token::XdgActivationTokenV1, ()> for State {
    fn request(state: &mut Self, _: &Client, object: &token::XdgActivationTokenV1, request: token::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        // The serial, application and surface it may tell of are not needed here.
        if let token::Request::Commit = request {
            let Some(secret) = secret() else { return };
            let known = &mut state.ext.activation.tokens;
            if known.len() >= TOKENS {
                known.remove(0);
            }
            known.push(secret.clone());
            object.done(secret);
        }
    }
}
