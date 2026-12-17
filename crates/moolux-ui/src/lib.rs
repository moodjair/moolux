//! What desktop applications are built from: the desktop's own programs, and the browser,
//! which is built apart.

pub mod app;
pub mod canvas;
pub mod clip;
pub mod dialog;
pub mod i18n;
pub mod ipc;
pub mod keys;
pub mod theme;
pub mod ui;
pub mod uri;
pub mod winsize;
// Shared with the shell so the terminal and the programs in it agree on how many
// columns each character takes.
#[path = "../../moolux-sh/src/unicode.rs"]
pub mod unicode;
