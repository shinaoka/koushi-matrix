#![recursion_limit = "256"]

mod attention_surface;
mod crypto_pending_work;
mod event_cache;
mod identity_reset_auth;
mod issue_1105_password_audit;
mod issue_1503_deactivate_account;
mod late_decrypted_verification_request;
mod legacy_sso_callback;
mod login_discovery;
mod login_rate_limit;
mod login_store_lifecycle;
mod password_login;
mod room_address;
mod room_member_membership;
mod room_pinned_events;
mod ruma_backport;
mod sliding_sync_discovery;
mod space_topic_projection;
mod timeline_gap_adapter;
