//! Experimental native Koushi client (#2566). Core owns all product state;
//! this crate only lays it out, handles text input, and dispatches commands.

// GPUI Kit's macros name the crate `gpui`.
extern crate gpui_kit as gpui;

/// The build that replaces the Tauri client and uses its accounts.
pub const OFFICIAL: bool = cfg!(feature = "official");

/// What this application calls itself.
pub const NAME: &str = if OFFICIAL { "Koushi" } else { "Koushi GPUI" };

#[cfg(all(feature = "official", feature = "local-qa"))]
compile_error!("a build for checks must never open real accounts");

// Every release would look newer to it, older ones too.
#[cfg(feature = "official")]
const _: () = assert!(!matches!(env!("CARGO_PKG_VERSION").as_bytes(), b"0.0.0"));

pub mod about;
pub mod access;
pub mod accounts;
pub mod app;
pub mod assistants;
pub mod avatar;
pub mod composer;
pub mod data_dir;
pub mod date_jump;
pub mod diagnostics;
pub mod direct_message;
pub mod emoji_picker;
pub mod explore;
pub mod failure;
pub mod format;
pub mod gif_media;
pub mod i18n;
pub mod image_viewer;
pub mod instance;
pub mod invites_view;
pub mod key_question;
#[cfg(any(test, not(feature = "local-qa")))]
pub mod keychain;
pub mod layout;
pub mod math;
pub mod media;
mod notification_permission;
pub mod notifications;
pub mod panels;
pub mod pdf;
pub mod pdf_viewer;
pub mod picture;
pub mod player;
pub mod predecessor;
pub mod preview;
pub mod rail;
pub mod rail_overflow;
pub mod recovery_key;
pub mod resident;
pub mod room_dialogs;
pub mod room_manage;
pub mod row;
pub mod search;
pub mod session;
pub mod settings;
pub mod shell;
pub mod shortcuts;
pub mod sidebar;
pub mod space_members;
pub mod spaces;
pub mod spelling;
pub mod store;
pub mod theme;
pub mod timeline_view;
pub mod tray;
pub mod ui;
pub mod updates;
pub mod verification;

/// Values that prefill the sign-in form. Never logged.
#[derive(Clone, Default, serde::Deserialize)]
pub struct Login {
    pub homeserver: String,
    pub username: String,
    pub password: String,
    /// The default server of a build that only reaches this computer.
    #[serde(default)]
    pub default_server: Option<String>,
}
