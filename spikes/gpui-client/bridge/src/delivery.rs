//! What a recipient of a notification destination would see, by Core's own
//! digest renderer.

pub use koushi_core::notification_delivery::digest::NotificationDeliveryPreview;
use koushi_core::notification_delivery::digest::{
    NotificationDeliveryPreviewSample, preview_digest,
};
pub use koushi_notify::{ServerChanSendKeyError, validate_serverchan_sendkey};
use koushi_state::{CatalogLocale, NotificationSinkSettings};

/// Renders a sample message under an unsaved destination. Nothing is stored
/// or sent.
pub fn preview_notification_delivery(
    sink: &NotificationSinkSettings,
    partner_user_id: String,
    partner_alias: String,
    message_text: String,
    locale: CatalogLocale,
) -> NotificationDeliveryPreview {
    let sample = NotificationDeliveryPreviewSample {
        partner_user_id,
        partner_alias,
        message_text,
    };
    preview_digest(sink, &sample, locale)
}
