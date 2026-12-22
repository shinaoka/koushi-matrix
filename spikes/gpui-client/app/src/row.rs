//! Draws one timeline item.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, text::TextView, v_flex},
    *,
};
use koushi_gpui_bridge::protocol::{TimelineItem, TimelineItemId, TimelineMediaKind};

use crate::{
    media::{MediaCache, MediaState},
    store::Store,
    timeline_view::TimelineView,
};

/// What the reader asked for on a row; the pane that owns the view acts on it.
#[derive(Clone)]
pub enum RowEvent {
    Reply(TimelineItem),
    Edit(TimelineItem),
    OpenThread {
        root_event_id: String,
    },
    /// Show the event a reply quotes.
    Reveal {
        event_id: String,
    },
    OpenImage {
        event_id: String,
    },
}

pub struct RowProps {
    pub item: TimelineItem,
    pub previous: Option<TimelineItem>,
    pub in_thread: bool,
    pub highlighted: bool,
    pub unread_divider: bool,
    pub view: Entity<TimelineView>,
    pub store: Entity<Store>,
    pub media: Entity<MediaCache>,
}

pub fn render(props: RowProps, _window: &mut Window, cx: &mut App) -> AnyElement {
    let item = &props.item;
    if item.is_hidden {
        return Empty.into_any_element();
    }
    let id = match &item.id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        TimelineItemId::Transaction { transaction_id } => transaction_id.clone(),
        TimelineItemId::Synthetic { synthetic_id } => synthetic_id.clone(),
    };
    let sender = item
        .sender_label
        .clone()
        .or_else(|| item.sender.clone())
        .unwrap_or_default();
    let mut body = v_flex().min_w_0().flex_1().gap_1().child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .child(sender),
    );
    if let (Some(media), TimelineItemId::Event { event_id }) = (&item.media, &item.id)
        && media.kind == TimelineMediaKind::Image
    {
        let room = props.view.read(cx).key().room_id().to_owned();
        let state = props
            .media
            .update(cx, |cache, cx| cache.get(&room, event_id, cx));
        let (w, h) = (
            media.width.unwrap_or(320) as f32,
            media.height.unwrap_or(240) as f32,
        );
        let scale = (420. / w).min(320. / h).min(1.);
        let frame = div().w(px(w * scale)).h(px(h * scale)).bg(cx.theme().muted);
        body = body.child(match state {
            MediaState::Ready(path) => frame.child(img(path).size_full()),
            _ => frame,
        });
    } else if let Some(formatted) = &item.formatted {
        body = body.child(
            TextView::html(SharedString::from(id.clone()), formatted.html.clone()).selectable(true),
        );
    } else if let Some(text) = &item.body {
        body = body.child(div().w_full().child(text.clone()));
    }
    h_flex()
        .id(SharedString::from(id))
        .w_full()
        .items_start()
        .px_4()
        .py_1()
        .child(body)
        .into_any_element()
}
