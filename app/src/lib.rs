//! What RGB Studio does besides showing its window: finding and starting its
//! helpers, the admin start, hardware detection. The window and what the page
//! can ask for are in the program itself (main.rs).

// Much of it is only used by the parts for Windows.
#![cfg_attr(not(windows), allow(dead_code))]

pub mod actions;
pub mod backend;
pub mod bounds;
pub mod desktop_user;
pub mod hw;
#[cfg(windows)]
pub mod installer;
pub mod job;
pub mod launcher;
pub mod monitors;
pub mod net;
pub mod paths;
#[cfg(windows)]
pub mod power;
pub mod python;
pub mod sensors;
pub mod steam;
pub mod unload;
pub mod wallpapers;
pub mod workshop;

#[cfg(test)]
mod testdir;
