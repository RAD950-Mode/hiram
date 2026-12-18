//! # rm08-explore, the hardware-free part
//!
//! The RM-08's first test image (`src/main.rs`, radio only) shows its pages through this library: [`snap::Snap`]
//! holds what was read, [`pages`] turns it into text rows on any ferrite-ui panel, [`nav`] turns keys and the
//! knob into page steps and the two exits. All of it runs on the PC: tests, and tests/render.rs draws every page
//! to target/explore/*.png.
#![cfg_attr(not(test), no_std)]

pub mod nav;
pub mod pages;
pub mod snap;
