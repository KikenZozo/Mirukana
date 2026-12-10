//! Standalone addon that serves the user's OWN video library (a local folder) through the addon protocol.
//! It is not part of the application: it is never bundled, preinstalled or referenced by it. See README.md.

pub mod config;
pub mod scan;
pub mod server;
