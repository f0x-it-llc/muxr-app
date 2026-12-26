//! The `servers` feature slice: the server switcher's model, widgets and view model. Routeless.
//! `{data, domain, presentation}`: `data` persists each server's last snapshot; [`di`] is the composition-root seam.
//! `sessions` writes the last-seen handle through [`di`] and imports `ServersSwitcherController` for the server sheet, Go to and the reconnect duty.

pub mod data;
pub mod di;
pub mod domain;
pub mod presentation;
