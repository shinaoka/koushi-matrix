//! Pure timeline rules of the native client (#2899).
//!
//! Synchronous code over `koushi-protocol` and `koushi-state` values: no Core,
//! Matrix SDK, Tokio or GPUI type. The bridge re-exports `timeline` at its
//! original path; the app uses `body` and `links` directly and keeps rendering,
//! navigation and dispatch.

pub mod body;
pub mod links;
pub mod timeline;
