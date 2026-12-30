//! Windows process ownership and local supervisor transport.

#[cfg(windows)]
mod apache;
#[cfg(windows)]
pub mod client;
#[cfg(windows)]
pub mod control;
#[cfg(windows)]
pub mod database;
#[cfg(windows)]
mod jobs;
#[cfg(windows)]
pub mod ownership;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
mod sites;
#[cfg(windows)]
pub use sites::preview_site;
#[cfg(windows)]
pub mod wordpress;
