//! Pure timeline rules of the native client (#2899).
//!
//! Synchronous code over `koushi-protocol` and `koushi-state` values: no Core,
//! Matrix SDK, Tokio or GPUI type. The bridge re-exports `timeline` at its
//! original path; the app keeps rendering, navigation and dispatch.

pub mod timeline;
