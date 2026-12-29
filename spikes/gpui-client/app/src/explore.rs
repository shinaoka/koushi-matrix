//! The public room directory, and joining by address or link.
//!
//! The Explore pane of the shipped client: an address field (alias, room id or
//! `matrix.to` link) and a directory search with the server to ask. Both end
//! in Core's join preview, which shows the room before anything is joined.

use std::rc::Rc;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, VirtualListScrollHandle,
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex, v_virtual_list,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{
        AppState, DirectoryJoinState, DirectoryPreviewJoinability, DirectoryPreviewMembership,
        DirectoryPreviewState, DirectoryQuery, DirectoryQueryState, DirectoryRoomSummary,
        OperationFailureKind,
    },
};

use crate::{
    avatar,
    i18n::{t, tf, tn},
    sidebar::dispatch,
    store::Store,
    ui,
};

const PAGE: u32 = 20;

/// What the address field holds.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Room {
        id_or_alias: String,
        via: Vec<String>,
    },
    User,
    Unrecognised,
}

fn is_room_id_or_alias(entity: &str) -> bool {
    entity
        .strip_prefix(['#', '!'])
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(local, server)| {
            !local.is_empty() && !server.is_empty() && !entity.contains(char::is_whitespace)
        })
}

fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&segment[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An alias or room id, or a `matrix.to` link to one.
pub fn parse_target(text: &str) -> Target {
    let text = text.trim();
    let link = ["https://", "http://"]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .and_then(|rest| {
            let (host, fragment) = rest.split_once('#')?;
            let host = host.trim_end_matches('/').to_lowercase();
            (host == "matrix.to" || host == "www.matrix.to").then_some(fragment)
        });
    let (entity, via) = match link {
        Some(fragment) => {
            let fragment = fragment.strip_prefix('/').unwrap_or(fragment);
            let (path, query) = fragment.split_once('?').unwrap_or((fragment, ""));
            let entity = decode(path.split('/').next().unwrap_or_default());
            let via = query
                .split('&')
                .filter_map(|pair| pair.strip_prefix("via="))
                .map(decode)
                .collect();
            (entity, via)
        }
        None => (text.to_owned(), Vec::new()),
    };
    if entity.starts_with('@') {
        return Target::User;
    }
    if is_room_id_or_alias(&entity) {
        let mut via = via;
        if via.is_empty()
            && let Some((_, server)) = entity.split_once(':')
        {
            via.push(server.to_owned());
        }
        return Target::Room {
            id_or_alias: entity,
            via,
        };
    }
    Target::Unrecognised
}

/// The text of a directory failure.
pub fn failure_text(kind: OperationFailureKind) -> SharedString {
    t(match kind {
        OperationFailureKind::Forbidden => "directory.failureForbidden",
        OperationFailureKind::NotFound => "directory.failureNotFound",
        OperationFailureKind::Network => "directory.failureNetwork",
        OperationFailureKind::Timeout => "directory.failureTimeout",
        OperationFailureKind::TooLarge => "directory.failureTooLarge",
        OperationFailureKind::Invalid => "directory.failureInvalid",
        _ => "directory.failureSdk",
    })
}

/// Name of a directory entry: its own, else its alias, else a word for what
/// it is.
fn display_name(room: &DirectoryRoomSummary) -> String {
    let space = room.room_type.as_deref() == Some("m.space");
    if room.name.trim().is_empty() {
        room.canonical_alias
            .clone()
            .filter(|alias| !alias.trim().is_empty())
            .unwrap_or_else(|| {
                t(if space {
                    "directory.unnamedSpace"
                } else {
                    "directory.unnamedRoom"
                })
                .to_string()
            })
    } else {
        room.name.clone()
    }
}

/// What a result is joined by: its alias, else its id, since a public space
/// often has no alias and would otherwise be findable but unjoinable.
fn join_target(room: &DirectoryRoomSummary) -> (String, Vec<String>) {
    let target = room
        .canonical_alias
        .clone()
        .filter(|alias| !alias.trim().is_empty())
        .unwrap_or_else(|| room.room_id.clone());
    let via = target
        .split_once(':')
        .map(|(_, server)| vec![server.to_owned()])
        .unwrap_or_default();
    (target, via)
}

/// The Explore pane. Fill the main pane with it; with `address_first` the
/// address field has the focus.
pub fn view(
    store: Entity<Store>,
    address_first: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Explore> {
    cx.new(|cx| Explore::new(store, address_first, window, cx))
}

pub struct Explore {
    store: Entity<Store>,
    address: Entity<InputState>,
    term: Entity<InputState>,
    server: Entity<InputState>,
    notice: Option<&'static str>,
    /// Pages of the current search, appended as they are asked for.
    rooms: Vec<DirectoryRoomSummary>,
    seen_request: u64,
    scroll: VirtualListScrollHandle,
    focus_address: bool,
    preview_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<crate::panels::ui::Close> for Explore {}

impl Explore {
    pub fn new(
        store: Entity<Store>,
        address_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = crate::ui::text_input("directory.addressPlaceholder", window, cx);
        let term = crate::ui::text_input("directory.searchPlaceholder", window, cx);
        let server = crate::ui::text_input("directory.searchServerPlaceholder", window, cx);
        let mut subscriptions = vec![cx.observe_in(&store, window, |this, _, window, cx| {
            this.absorb(window, cx)
        })];
        for (input, address_field) in [(&address, true), (&term, false), (&server, false)] {
            subscriptions.push(
                cx.subscribe_in(
                    input,
                    window,
                    move |this, input, event, _, cx| match event {
                        InputEvent::Change if address_field => {
                            this.notice = None;
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. }
                            if !input.update(cx, |input, _| input.is_composing()) =>
                        {
                            if address_field {
                                this.preview_address(cx);
                            } else {
                                this.search(None, cx);
                            }
                        }
                        _ => {}
                    },
                ),
            );
        }
        // Whatever the view is closed by, Core's preview goes with it.
        subscriptions.push(cx.on_release(|this, cx| this.dismiss_preview(cx)));
        let mut this = Self {
            store,
            address,
            term,
            server,
            notice: None,
            rooms: Vec::new(),
            seen_request: 0,
            scroll: VirtualListScrollHandle::new(),
            focus_address: address_first,
            preview_open: false,
            _subscriptions: subscriptions,
        };
        this.absorb(window, cx);
        this
    }

    /// Takes the newest page of results from Core, and shows its preview.
    fn absorb(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        if let DirectoryQueryState::Results {
            request_id,
            query,
            rooms,
            ..
        } = &state.directory.query
            && *request_id != self.seen_request
        {
            self.seen_request = *request_id;
            if query.since.is_some() {
                self.rooms.extend(rooms.iter().cloned());
            } else {
                self.rooms = rooms.clone();
            }
        }
        let open = !matches!(state.directory.preview, DirectoryPreviewState::Closed);
        if open && !self.preview_open {
            let store = self.store.clone();
            let body = cx.new(|cx| PreviewDialog::new(store, window, cx));
            window.open_dialog(cx, move |dialog, _, _| {
                dialog
                    .title(t("directory.previewTitle"))
                    .w(px(440.))
                    .on_ok(|_, _, _| false)
                    .child(body.clone())
            });
        }
        self.preview_open = open;
        cx.notify();
    }

    fn text(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_owned()
    }

    fn search(&mut self, since: Option<String>, cx: &mut Context<Self>) {
        let term = Self::text(&self.term, cx);
        let server = Self::text(&self.server, cx);
        if since.is_none() {
            self.rooms.clear();
        }
        let query = DirectoryQuery {
            term: (!term.is_empty()).then_some(term),
            server_name: (!server.is_empty()).then_some(server),
            limit: Some(PAGE),
            since,
        };
        dispatch(&self.store, cx, "search the directory", |request_id| {
            CoreCommand::Room(RoomCommand::QueryDirectory { request_id, query })
        });
    }

    fn preview_address(&mut self, cx: &mut Context<Self>) {
        match parse_target(&Self::text(&self.address, cx)) {
            Target::Room { id_or_alias, via } => {
                self.notice = None;
                self.preview(id_or_alias, via, cx);
            }
            Target::User => self.notice = Some("directory.addressIsUser"),
            Target::Unrecognised => self.notice = Some("directory.addressNotRecognized"),
        }
        cx.notify();
    }

    fn preview(&self, room_id_or_alias: String, via_servers: Vec<String>, cx: &mut App) {
        dispatch(&self.store, cx, "preview the room", |request_id| {
            CoreCommand::Room(RoomCommand::PreviewJoinTarget {
                request_id,
                room_id_or_alias,
                via_servers,
            })
        });
    }

    fn dismiss_preview(&self, cx: &mut App) {
        dismiss(&self.store, cx);
    }

    /// A label above its field, as the shipped client lays out a search row.
    fn field(label: SharedString, input: &Entity<InputState>, cx: &App) -> Div {
        v_flex()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(Input::new(input))
    }

    fn section_title(text: SharedString, cx: &App) -> Div {
        div()
            .px(px(20.))
            .pt(px(16.))
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(cx.theme().muted_foreground)
            .child(SharedString::from(text.to_uppercase()))
    }

    fn helper(text: SharedString, cx: &App) -> Div {
        div()
            .px(px(20.))
            .pb(px(16.))
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    }

    fn chip(text: SharedString, cx: &App) -> Div {
        div()
            .flex_none()
            .px(px(7.))
            .py(px(2.))
            .rounded_full()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_xs()
            .text_color(rgb(crate::theme::tokens(cx).faint))
            .child(text)
    }

    fn result_row(&self, at: usize, state: &AppState, cx: &mut Context<Self>) -> AnyElement {
        let Some(room) = self.rooms.get(at) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let space = room.room_type.as_deref() == Some("m.space");
        let name = display_name(room);
        let (target, via) = join_target(room);
        let joining = matches!(
            &state.directory.join,
            DirectoryJoinState::Joining { room_id_or_alias, .. } if *room_id_or_alias == target
        );
        let failed = match &state.directory.join {
            DirectoryJoinState::Failed {
                room_id_or_alias,
                kind,
                ..
            } if *room_id_or_alias == target => Some(*kind),
            _ => None,
        };
        let detail = room
            .topic
            .clone()
            .filter(|topic| !topic.trim().is_empty())
            .or_else(|| {
                room.canonical_alias
                    .clone()
                    .filter(|a| !a.trim().is_empty())
            })
            .unwrap_or_else(|| t("directory.noAlias").to_string());
        h_flex()
            .id(SharedString::from(format!("directory-{}", room.room_id)))
            .test_support()
            .w_full()
            .min_w_0()
            .flex_none()
            .h(px(104.))
            .gap(px(12.))
            .items_start()
            .py(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(avatar::avatar(
                &self.store,
                None,
                &name,
                &room.room_id,
                40.,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                Self::chip(
                                    t(if space {
                                        "directory.spaceBadge"
                                    } else {
                                        "directory.roomBadge"
                                    }),
                                    cx,
                                )
                                .text_color(muted),
                            ),
                    )
                    .child(div().truncate().text_sm().text_color(muted).child(detail))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .overflow_hidden()
                            .child(Self::chip(
                                tn("directory.memberCount", room.joined_members),
                                cx,
                            ))
                            .when(room.world_readable, |this| {
                                this.child(Self::chip(t("directory.worldReadable"), cx))
                            })
                            .when(room.guest_can_join, |this| {
                                this.child(Self::chip(t("directory.guestCanJoin"), cx))
                            }),
                    )
                    .when_some(failed, |this, kind| {
                        this.child(ui::problem(
                            tf("directory.joinFailed", &[("reason", &failure_text(kind))]),
                            cx,
                        ))
                    }),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "directory-join-{}",
                    room.room_id
                )))
                .primary()
                .tooltip(tf("directory.joinRoom", &[("name", &name)]))
                .label(t(if joining {
                    "directory.joining"
                } else {
                    "directory.join"
                }))
                .disabled(joining)
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.preview(target.clone(), via.clone(), cx)
                    }),
                ),
            )
            .into_any_element()
    }
}

impl Render for Explore {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_address) {
            self.address.update(cx, |input, cx| input.focus(window, cx));
        }
        let state = self.store.read(cx).state().clone();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let querying = matches!(state.directory.query, DirectoryQueryState::Querying { .. });
        let next = match &state.directory.query {
            DirectoryQueryState::Results {
                next_batch: Some(token),
                ..
            } => Some(token.clone()),
            _ => None,
        };
        let failure = match &state.directory.query {
            DirectoryQueryState::Failed { kind, .. } => Some(*kind),
            _ => None,
        };
        let results_empty = matches!(state.directory.query, DirectoryQueryState::Results { .. })
            && self.rooms.is_empty();
        let sizes = Rc::new(
            (0..self.rooms.len())
                .map(|_| size(px(1.), px(104.)))
                .collect::<Vec<_>>(),
        );
        let has_rooms = !self.rooms.is_empty();
        let rows = state;
        v_flex()
            .id("explore")
            .debug_selector(|| "explore".to_owned())
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(crate::panels::ui::main_header(
                "icons/compass.svg",
                t("workspace.explore"),
                "explore-close",
                {
                    let this = cx.entity();
                    move |_, cx| this.update(cx, |_, cx| cx.emit(crate::panels::ui::Close))
                },
                cx,
            ))
            .child(
                v_flex()
                    .flex_none()
                    // The results take the rest of the height once there are any.
                    .h_auto()
                    .max_h(relative(if querying || has_rooms { 0.6 } else { 1. }))
                    .overflow_y_scrollbar()
                    .id("explore-forms")
                    .child(
                        v_flex()
                            .border_b_1()
                            .border_color(border)
                            .child(Self::section_title(t("directory.joinSectionTitle"), cx))
                            .child(
                                h_flex()
                                    .px(px(20.))
                                    .py(px(16.))
                                    .gap(px(10.))
                                    .items_end()
                                    .child(Self::field(
                                        t("directory.addressLabel"),
                                        &self.address,
                                        cx,
                                    ))
                                    .child(
                                        Button::new("directory-preview")
                                            .primary()
                                            .icon(Icon::empty().path("icons/compass.svg"))
                                            .label(t("directory.preview"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.preview_address(cx)
                                            })),
                                    ),
                            )
                            .child(Self::helper(t("directory.addressHelper"), cx))
                            .when_some(self.notice, |this, id| {
                                this.child(
                                    div()
                                        .px(px(20.))
                                        .pb(px(16.))
                                        .text_sm()
                                        .text_color(muted)
                                        .child(t(id)),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .child(Self::section_title(t("directory.searchSectionTitle"), cx))
                            .child(
                                h_flex()
                                    .px(px(20.))
                                    .py(px(16.))
                                    .gap(px(10.))
                                    .items_end()
                                    .flex_wrap()
                                    .child(
                                        Self::field(t("directory.searchTermLabel"), &self.term, cx)
                                            .min_w(px(180.)),
                                    )
                                    .child(
                                        Self::field(t("directory.searchServer"), &self.server, cx)
                                            .flex_none()
                                            .w(px(200.)),
                                    )
                                    .child(
                                        Button::new("directory-search")
                                            .primary()
                                            .icon(Icon::empty().path("icons/search.svg"))
                                            .label(t(if querying {
                                                "directory.searching"
                                            } else {
                                                "directory.search"
                                            }))
                                            .disabled(querying)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.search(None, cx)),
                                            ),
                                    ),
                            )
                            .child(Self::helper(t("directory.searchServerHelper"), cx)),
                    ),
            )
            .when_some(failure, |this, kind| {
                let text = tf("directory.searchFailed", &[("reason", &failure_text(kind))]);
                this.child(
                    div()
                        .debug_selector(|| "directory-failure".to_owned())
                        .px(px(20.))
                        .py(px(8.))
                        .text_sm()
                        .text_color(muted)
                        .child(text.clone())
                        .test_text(text),
                )
            })
            .child(
                v_flex()
                    .id("directory-results")
                    .debug_selector(|| "directory-results".to_owned())
                    .flex_1()
                    .min_h_0()
                    .px(px(20.))
                    .pt(px(12.))
                    .when(querying && !has_rooms, |this| {
                        this.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .py_3()
                                .text_sm()
                                .text_color(muted)
                                .child(Spinner::new().small())
                                .child(t("directory.searching")),
                        )
                    })
                    .when(results_empty, |this| {
                        this.child(ui::note(t("directory.noResults"), cx))
                    })
                    .when(has_rooms, |this| {
                        this.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .child(
                                    v_virtual_list(
                                        cx.entity(),
                                        "directory-list",
                                        sizes,
                                        move |this, range, _, cx| {
                                            range
                                                .map(|at| this.result_row(at, &rows, cx))
                                                .collect::<Vec<_>>()
                                        },
                                    )
                                    .track_scroll(&self.scroll),
                                )
                                .vertical_scrollbar(&self.scroll),
                        )
                    })
                    .when_some(next, |this, token| {
                        this.child(
                            h_flex().flex_none().justify_center().py_2().child(
                                Button::new("directory-more")
                                    .ghost()
                                    .label(t("activity.loadMore"))
                                    .disabled(querying)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.search(Some(token.clone()), cx)
                                    })),
                            ),
                        )
                    }),
            )
    }
}

fn dismiss(store: &Entity<Store>, cx: &mut App) {
    dispatch(store, cx, "close the preview", |request_id| {
        CoreCommand::Room(RoomCommand::DismissDirectoryPreview { request_id })
    });
}

/// "Join this room?": what Core's preview says about the room, and the way
/// to join it or, if it is joined already, to open it.
struct PreviewDialog {
    store: Entity<Store>,
    _subscriptions: Vec<Subscription>,
}

impl PreviewDialog {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Core closes the preview when the room is joined; the dialog goes too.
        let watch = cx.observe_in(&store, window, |this, _, window, cx| {
            if matches!(
                this.store.read(cx).state().directory.preview,
                DirectoryPreviewState::Closed
            ) {
                crate::ui::close_dialog(window, cx);
            }
            cx.notify();
        });
        let release = cx.on_release(|this, cx| dismiss(&this.store, cx));
        Self {
            store,
            _subscriptions: vec![watch, release],
        }
    }

    fn join(&self, room_id_or_alias: String, via_servers: Vec<String>, cx: &mut App) {
        dispatch(&self.store, cx, "join the room", |request_id| {
            CoreCommand::Room(RoomCommand::JoinDirectoryRoom {
                request_id,
                room_id_or_alias,
                via_servers,
            })
        });
    }
}

impl Render for PreviewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let muted = cx.theme().muted_foreground;
        let cancel = Button::new("preview-cancel")
            .ghost()
            .label(t("directory.previewCancel"))
            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx));
        let body = v_flex().id("directory-preview").w_full().min_w_0().gap_3();
        match &state.directory.preview {
            DirectoryPreviewState::Closed => body,
            DirectoryPreviewState::Loading { .. } => body
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().small())
                        .child(t("directory.previewLoading")),
                )
                .child(h_flex().justify_end().child(cancel)),
            DirectoryPreviewState::Failed { kind, .. } => body
                .child(ui::problem(
                    tf(
                        "directory.previewFailed",
                        &[("reason", &failure_text(*kind))],
                    ),
                    cx,
                ))
                .child(h_flex().justify_end().child(cancel)),
            DirectoryPreviewState::Ready {
                room_id_or_alias,
                via_servers,
                room,
                ..
            } => {
                let space = room.room_type.as_deref() == Some("m.space");
                let name = if room.name.trim().is_empty() {
                    room.canonical_alias.clone().unwrap_or_else(|| {
                        t(if space {
                            "directory.unnamedSpace"
                        } else {
                            "directory.unnamedRoom"
                        })
                        .to_string()
                    })
                } else {
                    room.name.clone()
                };
                let joined = room.membership == DirectoryPreviewMembership::Joined;
                // Only an outright invite-only rule makes a plain join
                // pointless; an unknown one stays offered.
                let note = if joined {
                    Some("directory.previewAlreadyJoined")
                } else {
                    match room.joinability {
                        DirectoryPreviewJoinability::Open => None,
                        DirectoryPreviewJoinability::InviteOnly => {
                            Some("directory.previewInviteOnly")
                        }
                        DirectoryPreviewJoinability::Restricted => {
                            Some("directory.previewRestricted")
                        }
                        DirectoryPreviewJoinability::Unknown => {
                            Some("directory.previewUnknownJoinRule")
                        }
                    }
                };
                let joining = matches!(
                    &state.directory.join,
                    DirectoryJoinState::Joining { room_id_or_alias: target, .. }
                        if target == room_id_or_alias
                );
                let failed = match &state.directory.join {
                    DirectoryJoinState::Failed {
                        room_id_or_alias: target,
                        kind,
                        ..
                    } if target == room_id_or_alias => Some(*kind),
                    _ => None,
                };
                let (target, via, room_id) = (
                    room_id_or_alias.clone(),
                    via_servers.clone(),
                    room.room_id.clone(),
                );
                let store = self.store.clone();
                body.child(
                    v_flex()
                        .gap(px(6.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::BOLD)
                                        .child(name),
                                )
                                .when(space, |this| {
                                    this.child(
                                        Explore::chip(t("directory.spaceBadge"), cx)
                                            .text_color(muted),
                                    )
                                }),
                        )
                        .when_some(
                            room.canonical_alias.clone().filter(|a| !a.is_empty()),
                            |this, alias| this.child(ui::muted(alias, cx)),
                        )
                        .when_some(
                            room.topic.clone().filter(|topic| !topic.is_empty()),
                            |this, topic| {
                                this.child(
                                    div().text_sm().text_color(muted).line_clamp(4).child(topic),
                                )
                            },
                        )
                        .child(ui::muted(
                            tn("directory.memberCount", room.joined_members),
                            cx,
                        ))
                        .when_some(note, |this, id| {
                            this.child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(cx.theme().warning)
                                    .child(t(id)),
                            )
                        })
                        .when_some(failed, |this, kind| {
                            this.child(ui::problem(
                                tf("directory.joinFailed", &[("reason", &failure_text(kind))]),
                                cx,
                            ))
                        }),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(cancel)
                        .child(if joined {
                            Button::new("preview-open")
                                .primary()
                                .label(t("directory.previewOpenRoom"))
                                .on_click(move |_, window, cx| {
                                    store.read(cx).bridge().select_room(room_id.clone());
                                    window.close_all_dialogs(cx);
                                })
                        } else {
                            Button::new("preview-join")
                                .primary()
                                .label(t(if joining {
                                    "directory.joining"
                                } else {
                                    "directory.join"
                                }))
                                .disabled(joining)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.join(target.clone(), via.clone(), cx)
                                }))
                        }),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn room(id: &str, via: &[&str]) -> Target {
        Target::Room {
            id_or_alias: id.to_owned(),
            via: via.iter().map(|s| s.to_string()).collect(),
        }
    }

    struct Pane(Entity<Explore>);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(600.)).h(px(480.)).child(self.0.clone())
        }
    }

    fn with_explore(
        cx: &mut gpui_kit::TestAppContext,
        state: AppState,
        tag: &str,
        check: impl FnOnce(&mut gpui_kit::VisualTestContext),
    ) {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::Root;
        use koushi_gpui_bridge::{Bridge, BridgeMsg};

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-explore-{tag}-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(std::sync::Arc::new(state))]),
                cx,
            )
        });
        let (_, vcx) = cx.add_window_view(|window, cx| {
            let explore = cx.new(|cx| Explore::new(store, false, window, cx));
            let pane = cx.new(|_| Pane(explore));
            Root::new(pane, window, cx)
        });
        let redraw = |vcx: &mut gpui_kit::VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        check(vcx);
    }

    #[gpui_kit::test]
    fn a_directory_failure_and_its_results_area_stay_inside_explore(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let mut state = AppState::default();
        state.directory.query = DirectoryQueryState::Failed {
            request_id: 1,
            query: DirectoryQuery::default(),
            kind: OperationFailureKind::Network,
        };
        with_explore(cx, state, "failure", |vcx| {
            let explore = vcx.debug_bounds("explore").expect("explore bounds");
            let failure = vcx
                .debug_bounds("directory-failure")
                .expect("failure banner");
            let results = vcx.debug_bounds("directory-results").expect("results area");
            assert!(
                failure.top() >= explore.top() && failure.bottom() <= explore.bottom(),
                "failure {failure:?} is outside explore {explore:?}"
            );
            assert!(
                results.top() >= explore.top() && results.bottom() <= explore.bottom(),
                "results {results:?} are outside explore {explore:?}"
            );
            assert!(
                failure.top() < results.top(),
                "failure {failure:?} should sit above results {results:?}"
            );
        });
    }

    #[gpui_kit::test]
    fn directory_results_with_rooms_stay_inside_explore(cx: &mut gpui_kit::TestAppContext) {
        let rooms: Vec<DirectoryRoomSummary> = (0..5)
            .map(|index| DirectoryRoomSummary {
                room_id: format!("!room{index}:example.invalid"),
                canonical_alias: Some(format!("#room{index}:example.invalid")),
                room_type: None,
                name: format!("Room {index}"),
                topic: None,
                avatar_url: None,
                joined_members: 1,
                world_readable: true,
                guest_can_join: false,
            })
            .collect();
        let mut state = AppState::default();
        state.directory.query = DirectoryQueryState::Results {
            request_id: 1,
            query: DirectoryQuery::default(),
            rooms,
            next_batch: None,
        };
        with_explore(cx, state, "rooms", |vcx| {
            let explore = vcx.debug_bounds("explore").expect("explore bounds");
            let results = vcx.debug_bounds("directory-results").expect("results area");
            assert!(
                results.top() >= explore.top() && results.bottom() <= explore.bottom(),
                "results {results:?} are outside explore {explore:?}"
            );
            assert!(
                results.size.height > px(0.),
                "results should have room left below the forms: {results:?}"
            );
        });
    }

    #[core::prelude::v1::test]
    fn aliases_and_ids_name_their_server() {
        assert_eq!(
            parse_target(" #room:example.org "),
            room("#room:example.org", &["example.org"])
        );
        assert_eq!(
            parse_target("!abc:example.org"),
            room("!abc:example.org", &["example.org"])
        );
    }

    #[core::prelude::v1::test]
    fn links_are_taken_apart() {
        assert_eq!(
            parse_target("https://matrix.to/#/%23room%3Aexample.org?via=a.org&via=b.org"),
            room("#room:example.org", &["a.org", "b.org"])
        );
        assert_eq!(
            parse_target("https://matrix.to/#/#room:example.org/$event"),
            room("#room:example.org", &["example.org"])
        );
    }

    #[core::prelude::v1::test]
    fn users_and_nonsense_are_refused() {
        assert_eq!(parse_target("@me:example.org"), Target::User);
        assert_eq!(
            parse_target("https://matrix.to/#/@me:example.org"),
            Target::User
        );
        assert_eq!(parse_target("hello"), Target::Unrecognised);
        assert_eq!(parse_target("#room"), Target::Unrecognised);
        assert_eq!(
            parse_target("https://example.org/#/#a:b"),
            Target::Unrecognised
        );
    }
}
