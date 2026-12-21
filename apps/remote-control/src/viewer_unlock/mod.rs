//! Desktop viewer only. Remote account identifiers are raw SID bytes.
mod credentials;
mod flow;
#[cfg(windows)]
mod connection;
#[cfg(windows)]
mod local;
#[cfg(windows)]
pub(crate) use connection::{UnlockConnection, is_available, set_active, start, take_notice};
#[cfg(target_os = "macos")]
mod disabled;
#[cfg(target_os = "macos")]
pub(crate) use disabled::{UnlockConnection, set_active};
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use flow::Offer;
