//! neopush-core: everything that does not depend on the hardware platform.
//!
//! This crate is `no_std` and allocation free so it can run on bare metal
//! (STM32 etc.) as well as on Linux. Platform access goes through the traits
//! in [`hal`]. Time is never read here: callers pass a monotonic microsecond
//! timestamp in, which keeps everything testable with simulated time.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod app;
pub mod clock;
pub mod fmt;
pub mod hal;
pub mod midi;
pub mod push;
pub mod scale;
pub mod seq;
pub mod usbmidi;
