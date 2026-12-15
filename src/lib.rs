//! Core of Fortnite Settings Transfer: Epic sign-in, Fortnite cloud storage, local backups and
//! the copy / restore logic. The window (`main.rs`) and the console probe (`bin/probe.rs`) both
//! build on this.

pub mod epic_api;
pub mod game_process;
pub mod presets;
pub mod sav;
pub mod secure_store;
pub mod settings_view;
pub mod storage;
pub mod transfer;
