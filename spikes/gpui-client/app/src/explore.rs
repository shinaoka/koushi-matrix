//! The public room directory, and joining by address or link.
//!
//! One dialog: an address field (alias, room id or `matrix.to` link) and a
//! directory search with the server to ask. Both end in Core's join preview,
//! which shows the room before anything is joined.

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, VirtualListScrollHandle, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        spinner::Spinner,
        v_flex, v_virtual_list,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{
        DirectoryJoinState, DirectoryPreviewJoinability, DirectoryPreviewMembership,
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
            && i + 2 < bytes.len() + 0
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
fn failure_text(kind: OperationFailureKind) -> SharedString {
    t(match kind {
        OperationFailureKind::Forbidden => "directory.failureForbidden",
        OperationFailureKind::NotFound => "directory.failureNotFound",
        OperationFailureKind::Network => "directory.failureNetwork",
        OperationFailureKind::Timeout => "directory.failureTimeout",
        OperationFailureKind::Invalid => "directory.failureInvalid",
        _ => "directory.failureSdk",
    })
}

/// Opens the directory.
pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    open_with(store, false, window, cx);
}

/// Opens the same dialog with the address field focused: joining by address.
pub fn open_join(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    open_with(store, true, window, cx);
}

fn open_with(store: Entity<Store>, address: bool, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Explore::new(store, address, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("workspace.explore"))
            .w(px(620.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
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
    _subscriptions: Vec<Subscription>,
}

impl Explore {
    fn new(
        store: Entity<Store>,
        address_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("directory.addressPlaceholder")));
        let term =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("directory.searchPlaceholder")));
        let server = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("directory.searchServerPlaceholder"))
        });
        let mut subscriptions = vec![cx.observe(&store, |this, _, cx| this.absorb(cx))];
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
        // Whatever the dialog is closed by, Core's preview goes with it.
        subscriptions.push(cx.on_release(|this, cx| {
            dispatch(&this.store, cx, "close the preview", |request_id| {
                CoreCommand::Room(RoomCommand::DismissDirectoryPreview { request_id })
            });
        }));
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
            _subscriptions: subscriptions,
        };
        this.absorb(cx);
        this
    }

    /// Takes the newest page of results from Core.
    fn absorb(&mut self, cx: &mut Context<Self>) {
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

    fn join(&self, room_id_or_alias: String, via_servers: Vec<String>, cx: &mut App) {
        dispatch(&self.store, cx, "join the room", |request_id| {
            CoreCommand::Room(RoomCommand::JoinDirectoryRoom {
                request_id,
                room_id_or_alias,
                via_servers,
            })
        });
    }

    fn dismiss_preview(&self, cx: &mut App) {
        dispatch(&self.store, cx, "close the preview", |request_id| {
            CoreCommand::Room(RoomCommand::DismissDirectoryPreview { request_id })
        });
    }

    fn field(label: SharedString, input: &Entity<InputState>) -> impl IntoElement {
        v_flex()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
            .child(Input::new(input))
    }

    fn preview_card(
        &self,
        state: &koushi_gpui_bridge::state::AppState,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let card = v_flex()
            .id("directory-preview")
            .w_full()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border);
        match &state.directory.preview {
            DirectoryPreviewState::Closed => None,
            DirectoryPreviewState::Loading { .. } => Some(
                card.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Spinner::new().small())
                        .child(t("directory.previewLoading")),
                )
                .into_any_element(),
            ),
            DirectoryPreviewState::Failed { kind, .. } => Some(
                card.child(tf(
                    "directory.previewFailed",
                    &[("reason", &failure_text(*kind))],
                ))
                .child(
                    Button::new("preview-cancel")
                        .label(t("directory.previewCancel"))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_preview(cx))),
                )
                .into_any_element(),
            ),
            DirectoryPreviewState::Ready {
                room_id_or_alias,
                via_servers,
                room,
                ..
            } => {
                let name = if room.name.trim().is_empty() {
                    room.canonical_alias
                        .clone()
                        .unwrap_or_else(|| t("directory.unnamedRoom").to_string())
                } else {
                    room.name.clone()
                };
                let joinability = match room.joinability {
                    DirectoryPreviewJoinability::Open => None,
                    DirectoryPreviewJoinability::InviteOnly => Some("directory.previewInviteOnly"),
                    DirectoryPreviewJoinability::Restricted => Some("directory.previewRestricted"),
                    DirectoryPreviewJoinability::Unknown => {
                        Some("directory.previewUnknownJoinRule")
                    }
                };
                let joined = room.membership == DirectoryPreviewMembership::Joined;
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
                Some(
                    card.child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(avatar::avatar(
                                &self.store,
                                None,
                                &name,
                                room_id_or_alias,
                                32.,
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div().truncate().text_xs().text_color(muted).child(
                                            room.canonical_alias.clone().unwrap_or_else(|| {
                                                t("directory.noAlias").to_string()
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .when_some(
                        room.topic.clone().filter(|t| !t.is_empty()),
                        |this, topic| this.child(div().text_sm().line_clamp(4).child(topic)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tn("directory.memberCount", room.joined_members)),
                    )
                    .when_some(joinability, |this, id| {
                        this.child(div().text_xs().text_color(muted).child(t(id)))
                    })
                    .when(joined, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("directory.previewAlreadyJoined")),
                        )
                    })
                    .when_some(failed, |this, kind| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(tf(
                            "directory.joinFailed",
                            &[("reason", &failure_text(kind))],
                        )))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("preview-cancel")
                                    .ghost()
                                    .label(t("directory.previewCancel"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.dismiss_preview(cx)),
                                    ),
                            )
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
                    .into_any_element(),
                )
            }
        }
    }

    fn result_row(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(room) = self.rooms.get(at) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let alias = room
            .canonical_alias
            .clone()
            .filter(|a| !a.trim().is_empty());
        let space = room.room_type.as_deref() == Some("m.space");
        let name = if room.name.trim().is_empty() {
            alias.clone().unwrap_or_else(|| {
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
        // A public space often has no alias; the room id still joins.
        let target = alias.clone().unwrap_or_else(|| room.room_id.clone());
        let via = target
            .split_once(':')
            .map(|(_, server)| vec![server.to_owned()])
            .unwrap_or_default();
        ui::list_row(
            SharedString::from(format!("directory-{}", room.room_id)),
            false,
            cx,
        )
        .test_support()
        .role(Role::Button)
        .aria_label(tf("directory.joinRoom", &[("name", &name)]))
        .h(rems(3.5))
        .child(avatar::avatar(
            &self.store,
            None,
            &name,
            &room.room_id,
            32.,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .items_baseline()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .child(t(if space {
                                    "directory.spaceBadge"
                                } else {
                                    "directory.roomBadge"
                                })),
                        ),
                )
                .child(
                    div().truncate().text_xs().text_color(muted).child(
                        room.topic
                            .clone()
                            .filter(|t| !t.trim().is_empty())
                            .or(alias)
                            .unwrap_or_else(|| t("directory.noAlias").to_string()),
                    ),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child(tn("directory.memberCount", room.joined_members)),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.preview(target.clone(), via.clone(), cx)))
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
        let preview = self.preview_card(&state, cx);
        let rem = window.rem_size();
        let sizes = Rc::new(
            (0..self.rooms.len())
                .map(|_| size(px(1.), rems(3.5).to_pixels(rem)))
                .collect::<Vec<_>>(),
        );
        let has_rooms = !self.rooms.is_empty();
        // The dialog's own chrome (title, padding) takes about 8rem; the body
        // scrolls inside what is left of a small window.
        let room =
            (window.viewport_size().height - rems(8.).to_pixels(rem)).max(rems(10.).to_pixels(rem));
        v_flex()
            .id("explore-body")
            .w_full()
            .min_w_0()
            .max_h(room)
            .overflow_y_scroll()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("directory.joinSectionTitle")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_end()
                            .child(Self::field(t("directory.addressLabel"), &self.address))
                            .child(
                                Button::new("directory-preview")
                                    .label(t("directory.preview"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.preview_address(cx)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t(self.notice.unwrap_or("directory.addressHelper"))),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("directory.searchSectionTitle")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_end()
                            .child(Self::field(t("directory.searchTermLabel"), &self.term))
                            .child(Self::field(t("directory.searchServer"), &self.server))
                            .child(
                                Button::new("directory-search")
                                    .primary()
                                    .label(t(if querying {
                                        "directory.searching"
                                    } else {
                                        "directory.search"
                                    }))
                                    .disabled(querying)
                                    .on_click(cx.listener(|this, _, _, cx| this.search(None, cx))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t("directory.searchServerHelper")),
                    ),
            )
            .when_some(preview, |this, card| this.child(card))
            .when_some(failure, |this, kind| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(tf(
                    "directory.searchFailed",
                    &[("reason", &failure_text(kind))],
                )))
            })
            .when(querying && !has_rooms, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().small())
                        .child(t("directory.searching")),
                )
            })
            .when(results_empty, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t("directory.noResults")),
                )
            })
            .when(has_rooms, |this| {
                this.child(
                    div().id("directory-results").w_full().h(rems(15.0)).child(
                        v_virtual_list(
                            cx.entity(),
                            "directory-list",
                            sizes,
                            |this, range, _, cx| {
                                range.map(|at| this.result_row(at, cx)).collect::<Vec<_>>()
                            },
                        )
                        .track_scroll(&self.scroll),
                    ),
                )
            })
            .when_some(next, |this, token| {
                this.child(
                    h_flex().justify_center().child(
                        Button::new("directory-more")
                            .ghost()
                            .label(t("activity.loadMore"))
                            .disabled(querying)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.search(Some(token.clone()), cx)
                            })),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str, via: &[&str]) -> Target {
        Target::Room {
            id_or_alias: id.to_owned(),
            via: via.iter().map(|s| s.to_string()).collect(),
        }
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
