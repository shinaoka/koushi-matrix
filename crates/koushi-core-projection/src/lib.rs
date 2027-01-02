//! Pure projections between Core's state and its consumers (#2899).
//!
//! Synchronous rules over `koushi-state` and `koushi-protocol` values: no I/O
//! and no Matrix SDK, Tokio, GPUI or Tauri type. `koushi-core` owns
//! generations, publication and connection lifetimes, and re-exports these
//! modules at their original paths. This crate never depends on `koushi-core`.

pub mod event_projection;
pub mod state_delta;
pub mod timeline_visibility;

pub use state_delta::build_state_delta;
