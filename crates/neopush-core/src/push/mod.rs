//! Ableton Push 1 protocol: controls, input events, LED/display commands and
//! a small driver that keeps a shadow of the device state.
//!
//! See `docs/push1-protocol.md` for the reference and its verification state.

pub mod color;
pub mod command;
pub mod controls;
pub mod display;
pub mod driver;
pub mod event;

pub use color::{BiColor, BiLed, Blink, MonoLed, Rgb};
pub use controls::{Button, Encoder, LedKind, Pad};
pub use display::Display;
pub use driver::Push;
pub use event::PushEvent;

/// USB vendor id (Akai Professional, who built the Push 1).
pub const USB_VID: u16 = 0x09E8;
/// USB product id of the Push 1.
pub const USB_PID: u16 = 0x0015;
