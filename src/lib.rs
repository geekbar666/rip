// rip's code, shared by the two programs: `rip` (the window, src/main.rs) and `rip-tui` (the terminal,
// src/bin/rip-tui.rs). Two programs because a Windows program is either a window app or a console app.
pub mod app;
pub mod auth;
pub mod fonts;
pub mod ftraster;
pub mod img;
pub mod mc;
pub mod mods;
pub mod net;
pub mod picker;
pub mod skin3d;
pub mod store;
pub mod term;
pub mod tui;
