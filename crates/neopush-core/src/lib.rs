//! neopush-core: everything that does not depend on the hardware platform.
//!
//! This crate is `no_std` and allocation free so it can run on bare metal
//! (STM32 etc.) as well as on Linux. Platform access goes through the traits
//! in [`hal`].
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod hal;
pub mod midi;
pub mod push;
