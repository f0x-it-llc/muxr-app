//! Feature slices, each `{domain, data, presentation}`. [`pro`] and [`servers`] are routeless:
//! `pro` owns the entitlement other features gate on, `servers` the server switcher's model.
//! [`monitor`] holds the host vitals and process table, [`attention`] the agents that need the user.

pub mod attention;
pub mod connect;
pub mod monitor;
pub mod pro;
pub mod servers;
pub mod sessions;
pub mod settings;
pub mod terminal;
