//! Export the history of a room, or of every room of a Space, into a folder.
//! Core writes the archive and reports progress; this view picks the folder
//! (the platform dialog), turns the dates the user typed into instants in the
//! platform time zone, and shows what Core reports. The folder path goes to
//! Core only, through the bridge.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputState,
        radio::RadioGroup,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand, HistoryExportLabels, HistoryExportRequest, RequestId},
    state::{
        HistoryExportFailureKind, HistoryExportRange, HistoryExportRoom,
        HistoryExportRoomFailureKind, HistoryExportRoomPhase, HistoryExportScope,
        HistoryExportState,
    },
};

use super::ui;
use crate::{
    i18n::{language_tag, t, tf},
    store::Store,
};

/// What the dialog exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Room {
        room_id: String,
        name: String,
        encrypted: bool,
    },
    Space {
        space_id: String,
        name: String,
    },
}

impl Target {
    fn name(&self) -> &str {
        match self {
            Target::Room { name, .. } | Target::Space { name, .. } => name,
        }
    }

    fn scope(&self) -> HistoryExportScope {
        match self {
            Target::Room { room_id, .. } => HistoryExportScope::Room {
                room_id: room_id.clone(),
            },
            Target::Space { space_id, .. } => HistoryExportScope::Space {
                space_id: space_id.clone(),
            },
        }
    }

    fn is_space(&self) -> bool {
        matches!(self, Target::Space { .. })
    }
}

/// Opens the export dialog for a room or a Space (from the room and Space menus).
pub fn open_history_export(
    store: Entity<Store>,
    target: Target,
    window: &mut Window,
    cx: &mut App,
) {
    let title = t(if target.is_space() {
        "historyExport.spaceTitle"
    } else {
        "historyExport.title"
    });
    let view = cx.new(|cx| ExportDialog::new(store, target, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(480.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

// ---- platform half: dates, zone, labels -----------------------------------

fn platform_zone() -> TimeZone {
    TimeZone::try_system()
        .ok()
        .filter(|zone| zone.iana_name().is_some())
        .unwrap_or(TimeZone::UTC)
}

fn zone_name(zone: &TimeZone) -> String {
    zone.iana_name().unwrap_or("UTC").to_owned()
}

fn start_of_day_ms(date: Date, zone: &TimeZone) -> Option<u64> {
    // A midnight inside a clock change resolves to the first instant after
    // the gap, which is still the first instant of that day.
    let ms = date
        .to_zoned_datetime(zone.clone())
        .ok()?
        .timestamp()
        .as_millisecond();
    u64::try_from(ms).ok()
}

/// 00:00 of the start day to 00:00 of the day after the (inclusive) end day,
/// both in `zone`. Core validates the result again.
pub(crate) fn resolve_range(start: &str, end: &str, zone: &TimeZone) -> Option<HistoryExportRange> {
    let start: Date = start.trim().parse().ok()?;
    let end: Date = end.trim().parse().ok()?;
    if start > end {
        return None;
    }
    Some(HistoryExportRange::Period {
        start_ms: start_of_day_ms(start, zone)?,
        end_exclusive_ms: start_of_day_ms(end.tomorrow().ok()?, zone)?,
        time_zone: zone_name(zone),
    })
}

/// The page text of an export in the active language; Core fills the
/// `{name}`-style placeholders.
pub(crate) fn labels() -> HistoryExportLabels {
    let raw = |id: &str| t(id).to_string();
    HistoryExportLabels {
        lang: language_tag().to_owned(),
        edited: raw("historyExport.page.edited"),
        in_reply_to: raw("historyExport.page.inReplyTo"),
        reply_unavailable: raw("historyExport.page.replyUnavailable"),
        thread_reply: raw("historyExport.page.threadReply"),
        thread_root_link: raw("historyExport.page.threadRootLink"),
        redacted: raw("historyExport.page.redacted"),
        undecryptable: raw("historyExport.page.undecryptable"),
        not_retrieved: raw("historyExport.page.notRetrieved"),
        too_large: raw("historyExport.page.tooLarge"),
        reactions: raw("historyExport.page.reactions"),
        times_in_zone: raw("historyExport.page.timesInZone"),
        exported_at: raw("historyExport.page.exportedAt"),
        range_all: raw("historyExport.page.rangeAll"),
        range_period: raw("historyExport.page.rangePeriod"),
        rooms_heading: raw("historyExport.page.roomsHeading"),
        status_completed: raw("historyExport.page.statusCompleted"),
        status_skipped: raw("historyExport.page.statusSkipped"),
        status_failed: raw("historyExport.page.statusFailed"),
        status_pending: raw("historyExport.page.statusPending"),
        events_count: raw("historyExport.page.eventsCount"),
        attachments_count: raw("historyExport.page.attachmentsCount"),
        failed_attachments_count: raw("historyExport.page.failedAttachmentsCount"),
        state_joined: raw("historyExport.page.stateJoined"),
        state_left: raw("historyExport.page.stateLeft"),
        state_invited: raw("historyExport.page.stateInvited"),
        state_removed: raw("historyExport.page.stateRemoved"),
        state_banned: raw("historyExport.page.stateBanned"),
        state_renamed: raw("historyExport.page.stateRenamed"),
        state_topic: raw("historyExport.page.stateTopic"),
        state_avatar: raw("historyExport.page.stateAvatar"),
        state_other: raw("historyExport.page.stateOther"),
    }
}

fn build_request(
    target: &Target,
    range: HistoryExportRange,
    zone: &TimeZone,
) -> HistoryExportRequest {
    HistoryExportRequest {
        scope: target.scope(),
        range,
        display_time_zone: zone_name(zone),
        export_date_utc_offset_minutes: zone.to_offset(Timestamp::now()).seconds() / 60,
        folder_name_stem: target.name().to_owned(),
        labels: labels(),
    }
}

/// What to submit once the folder dialog has answered: nothing when it was
/// dismissed.
pub(crate) fn plan(
    folder: Option<PathBuf>,
    request: HistoryExportRequest,
) -> Option<(PathBuf, HistoryExportRequest)> {
    folder.map(|folder| (folder, request))
}

// ---- state half: what Core reports ----------------------------------------

fn for_target(state: &HistoryExportState, target: &Target) -> bool {
    let scope = match state {
        HistoryExportState::Idle => return false,
        HistoryExportState::Preparing { scope, .. }
        | HistoryExportState::Running { scope, .. }
        | HistoryExportState::Completed { scope, .. }
        | HistoryExportState::Stopped { scope, .. }
        | HistoryExportState::Failed { scope, .. } => scope,
    };
    *scope == target.scope()
}

fn rooms_of(state: &HistoryExportState) -> &[HistoryExportRoom] {
    match state {
        HistoryExportState::Running { rooms, .. }
        | HistoryExportState::Completed { rooms, .. }
        | HistoryExportState::Stopped { rooms, .. }
        | HistoryExportState::Failed { rooms, .. } => rooms,
        _ => &[],
    }
}

fn settled_rooms(rooms: &[HistoryExportRoom]) -> usize {
    rooms.iter().filter(|r| r.phase.is_settled()).count()
}

fn failure_id(kind: HistoryExportFailureKind) -> &'static str {
    match kind {
        HistoryExportFailureKind::InvalidRange => "historyExport.failedInvalidRange",
        HistoryExportFailureKind::RoomNotFound => "historyExport.failedRoomNotFound",
        HistoryExportFailureKind::SpaceNotFound => "historyExport.failedSpaceNotFound",
        HistoryExportFailureKind::DestinationUnavailable => "historyExport.failedDestination",
        HistoryExportFailureKind::ManifestMismatch => "historyExport.failedManifestMismatch",
        HistoryExportFailureKind::Write => "historyExport.failedWrite",
        HistoryExportFailureKind::NoSpace => "historyExport.failedNoSpace",
        HistoryExportFailureKind::Network => "historyExport.failedNetwork",
        HistoryExportFailureKind::Sdk => "historyExport.failedSdk",
    }
}

fn room_phase_text(room: &HistoryExportRoom) -> String {
    let c = &room.counts;
    let n = |v: u64| v.to_string();
    match room.phase {
        HistoryExportRoomPhase::Pending => t("historyExport.phasePending").to_string(),
        HistoryExportRoomPhase::Fetching => tf(
            "historyExport.phaseFetching",
            &[("fetched", &n(c.fetched_events))],
        )
        .to_string(),
        HistoryExportRoomPhase::Attachments => tf(
            "historyExport.phaseAttachments",
            &[
                ("done", &n(c.attachments_done)),
                ("total", &n(c.attachments_total)),
            ],
        )
        .to_string(),
        HistoryExportRoomPhase::Rendering => t("historyExport.phaseRendering").to_string(),
        HistoryExportRoomPhase::Completed => tf(
            "historyExport.phaseCompleted",
            &[
                ("exported", &n(c.exported_events)),
                (
                    "attachments",
                    &n(c.attachments_done.saturating_sub(c.attachments_failed)),
                ),
            ],
        )
        .to_string(),
        HistoryExportRoomPhase::Skipped => t("historyExport.phaseSkipped").to_string(),
        HistoryExportRoomPhase::Failed => match room.failure_kind {
            Some(kind) => format!(
                "{}: {}",
                t("historyExport.phaseFailed"),
                t(match kind {
                    HistoryExportRoomFailureKind::Network => "historyExport.roomFailedNetwork",
                    HistoryExportRoomFailureKind::Sdk => "historyExport.roomFailedSdk",
                    HistoryExportRoomFailureKind::Write => "historyExport.roomFailedWrite",
                })
            ),
            None => t("historyExport.phaseFailed").to_string(),
        },
    }
}

// ---- the dialog -----------------------------------------------------------

struct ExportDialog {
    store: Entity<Store>,
    target: Target,
    zone: TimeZone,
    period: bool,
    start: Entity<InputState>,
    end: Entity<InputState>,
    /// The request this dialog started, so an earlier export's result is not
    /// shown as its own.
    submitted: Option<u64>,
    starting: bool,
    gave_up: bool,
    show_form: bool,
}

impl ExportDialog {
    fn new(
        store: Entity<Store>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zone = platform_zone();
        let today = ZonedDateTime::now()
            .with_time_zone(zone.clone())
            .date()
            .to_string();
        let date_input = |window: &mut Window, cx: &mut Context<Self>| {
            let today = today.clone();
            cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder("YYYY-MM-DD");
                input.set_value(today, window, cx);
                input
            })
        };
        let start = date_input(window, cx);
        let end = date_input(window, cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            target,
            zone,
            period: false,
            start,
            end,
            submitted: None,
            starting: false,
            gave_up: false,
            show_form: false,
        }
    }

    fn state(&self, cx: &App) -> HistoryExportState {
        self.store.read(cx).state().history_export.clone()
    }

    fn range(&self, cx: &App) -> Option<HistoryExportRange> {
        if !self.period {
            return Some(HistoryExportRange::AllAvailable);
        }
        resolve_range(
            self.start.read(cx).value().as_ref(),
            self.end.read(cx).value().as_ref(),
            &self.zone,
        )
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.range(cx) else {
            return;
        };
        let request = build_request(&self.target, range, &self.zone);
        self.starting = true;
        self.show_form = true;
        self.gave_up = false;
        self.submitted = None;
        // Unattended QA cannot drive a native folder dialog (as in the shipped client).
        #[cfg(feature = "driver")]
        let qa_folder = std::env::var_os("KOUSHI_QA_HISTORY_EXPORT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        #[cfg(not(feature = "driver"))]
        let qa_folder: Option<PathBuf> = None;
        let picked = qa_folder.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(t("historyExport.folderDialogTitle")),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let folder = match (qa_folder, picked) {
                (Some(folder), _) => Some(folder),
                (None, Some(picked)) => match picked.await {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    _ => None,
                },
                (None, None) => None,
            };
            this.update(cx, |this, cx| {
                this.starting = false;
                if let Some((folder, request)) = plan(folder, request) {
                    let action = t("historyExport.title");
                    let id = this.store.update(cx, |store, _| {
                        let id = store.bridge().export_history(folder, request);
                        store.watch(id, action);
                        id
                    });
                    this.watch_start(id.sequence, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Core admits the command asynchronously; when nothing shows up after a
    /// while the start was refused.
    fn watch_start(&mut self, sequence: u64, cx: &mut Context<Self>) {
        self.submitted = Some(sequence);
        self.gave_up = false;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            this.update(cx, |this, cx| {
                if this.submitted == Some(sequence) {
                    this.gave_up = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn stop(&self, request_id: u64, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("historyExport.stop"), |id| {
            CoreCommand::Account(AccountCommand::StopHistoryExport {
                request_id: id,
                target_request_id: RequestId {
                    connection_id: id.connection_id,
                    sequence: request_id,
                },
            })
        });
    }

    fn retry(&mut self, request_id: u64, cx: &mut Context<Self>) {
        self.show_form = true;
        let id = ui::send(&self.store, cx, t("historyExport.resume"), |id| {
            CoreCommand::Account(AccountCommand::RetryHistoryExport {
                request_id: id,
                target_request_id: RequestId {
                    connection_id: id.connection_id,
                    sequence: request_id,
                },
            })
        });
        self.watch_start(id.sequence, cx);
        cx.notify();
    }

    fn room_list(&self, rooms: &[HistoryExportRoom], cx: &App) -> Stateful<Div> {
        v_flex()
            .id("history-export-rooms")
            .w_full()
            .gap_1()
            .children(rooms.iter().map(|room| {
                let c = &room.counts;
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(room.display_name.clone()))
                    .child(ui_muted(room_phase_text(room), cx))
                    .when(
                        room.phase == HistoryExportRoomPhase::Completed && c.attachments_failed > 0,
                        |this| {
                            this.child(ui_muted(
                                tf(
                                    "historyExport.attachmentsFailed",
                                    &[("count", &c.attachments_failed.to_string())],
                                ),
                                cx,
                            ))
                        },
                    )
                    .when(
                        room.phase == HistoryExportRoomPhase::Completed
                            && c.undecryptable_events > 0,
                        |this| {
                            this.child(ui_muted(
                                tf(
                                    "historyExport.undecryptable",
                                    &[("count", &c.undecryptable_events.to_string())],
                                ),
                                cx,
                            ))
                        },
                    )
            }))
    }
}

fn ui_muted(text: impl Into<SharedString>, cx: &App) -> Div {
    crate::ui::muted(text, cx)
}

fn warning(text: SharedString, cx: &App) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .items_start()
        .text_xs()
        .text_color(cx.theme().warning)
        .child(div().flex_1().min_w_0().child(text))
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let here = for_target(&state, &self.target);
        let in_flight = here && state.active_request_id().is_some();
        let busy_elsewhere = !here && state.active_request_id().is_some();
        let request_id = state.request_id();
        let settled_here = here
            && !in_flight
            && match self.submitted {
                Some(id) => request_id == Some(id),
                None => !self.show_form,
            };
        let waiting_for_core =
            self.submitted.is_some() && !self.starting && !in_flight && !settled_here;

        let body = v_flex().w_full().min_w_0().gap_3();
        if in_flight {
            let (line, stop_requested) = match &state {
                HistoryExportState::Preparing { stop_requested, .. } => {
                    (t("historyExport.preparing"), *stop_requested)
                }
                HistoryExportState::Running {
                    rooms,
                    stop_requested,
                    ..
                } => (
                    tf(
                        "historyExport.roomsProgress",
                        &[
                            ("done", &settled_rooms(rooms).to_string()),
                            ("total", &rooms.len().to_string()),
                        ],
                    ),
                    *stop_requested,
                ),
                _ => (SharedString::default(), false),
            };
            let line = if stop_requested {
                t("historyExport.stopping")
            } else {
                line
            };
            let id = request_id.unwrap_or_default();
            return body
                .child(div().id("history-export-state").text_sm().child(line))
                .child(self.room_list(rooms_of(&state), cx))
                .child(ui_muted(t("historyExport.continuesInBackground"), cx))
                .child(
                    h_flex().justify_end().child(
                        Button::new("history-export-stop")
                            .label(t("historyExport.stop"))
                            .disabled(stop_requested)
                            .on_click(cx.listener(move |this, _, _, cx| this.stop(id, cx))),
                    ),
                );
        }
        if settled_here {
            let rooms = rooms_of(&state);
            let failed_rooms = rooms
                .iter()
                .filter(|r| r.phase == HistoryExportRoomPhase::Failed)
                .count();
            let lines: Vec<SharedString> = match &state {
                HistoryExportState::Completed { .. } if failed_rooms > 0 => vec![tf(
                    "historyExport.completedWithFailures",
                    &[("count", &failed_rooms.to_string())],
                )],
                HistoryExportState::Completed { .. } => vec![t("historyExport.completed")],
                HistoryExportState::Stopped { .. } => vec![t("historyExport.stopped")],
                HistoryExportState::Failed { failure_kind, .. } => {
                    vec![t("historyExport.failed"), t(failure_id(*failure_kind))]
                }
                _ => vec![],
            };
            let stopped = matches!(state, HistoryExportState::Stopped { .. });
            let can_retry = matches!(state, HistoryExportState::Failed { .. }) || failed_rooms > 0;
            let id = request_id.unwrap_or_default();
            return body
                .child(
                    v_flex()
                        .id("history-export-state")
                        .gap_1()
                        .text_sm()
                        .children(lines.into_iter().map(|l| div().child(l))),
                )
                .child(self.room_list(rooms, cx))
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_end()
                        .gap_2()
                        .when(stopped || can_retry, |this| {
                            this.child(
                                Button::new("history-export-retry")
                                    .label(t(if stopped {
                                        "historyExport.resume"
                                    } else {
                                        "historyExport.retryFailed"
                                    }))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.retry(id, cx)),
                                    ),
                            )
                        })
                        .child(
                            Button::new("history-export-again")
                                .label(t("historyExport.again"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submitted = None;
                                    this.show_form = true;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("history-export-done")
                                .primary()
                                .label(t("action.done"))
                                .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                        ),
                );
        }

        // The form.
        let start_text = self.start.read(cx).value().to_string();
        let end_text = self.end.read(cx).value().to_string();
        let valid_dates = !self.period || self.range(cx).is_some();
        let too_early = self.period
            && [&start_text, &end_text]
                .iter()
                .any(|d| d.trim().parse::<Date>().is_ok_and(|d| d.year() < 1970));
        let can_save = !self.starting && !busy_elsewhere && valid_dates && !too_early;
        let show_plaintext = match &self.target {
            Target::Space { .. } => true,
            Target::Room { encrypted, .. } => *encrypted,
        };
        let zone = zone_name(&self.zone);
        body.child(
            RadioGroup::new("history-export-range")
                .children([t("historyExport.rangeAll"), t("historyExport.rangePeriod")])
                .selected_index(Some(usize::from(self.period)))
                .on_change(cx.listener(|this, index: &usize, _, cx| {
                    this.period = *index == 1;
                    cx.notify();
                })),
        )
        .when(self.period, |this| {
            this.child(
                v_flex()
                    .gap_2()
                    .child(ui::labelled(
                        t("historyExport.startDate"),
                        &self.start,
                        false,
                    ))
                    .child(ui::labelled(t("historyExport.endDate"), &self.end, false))
                    .child(ui_muted(
                        tf("historyExport.timeZone", &[("timeZone", &zone)]),
                        cx,
                    ))
                    .when(!valid_dates || too_early, |this| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(t(
                            if too_early {
                                "historyExport.periodTooEarly"
                            } else {
                                "historyExport.invalidPeriod"
                            },
                        )))
                    }),
            )
        })
        .child(ui_muted(t("historyExport.availability"), cx))
        .child(warning(t("historyExport.attachments"), cx))
        .when(show_plaintext, |this| {
            this.child(warning(t("historyExport.plaintextWarning"), cx))
        })
        .child(ui_muted(t("historyExport.resumeHint"), cx))
        .when(busy_elsewhere, |this| {
            this.child(ui_muted(t("historyExport.busy"), cx))
        })
        .when(self.gave_up && waiting_for_core, |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(t("historyExport.notStarted")),
            )
        })
        .child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("history-export-cancel")
                        .label(t("action.cancel"))
                        .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                )
                .child(
                    Button::new("history-export-save")
                        .primary()
                        .label(t("historyExport.save"))
                        .disabled(!can_save)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.choose_folder(window, cx)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn period(range: Option<HistoryExportRange>) -> (u64, u64) {
        match range {
            Some(HistoryExportRange::Period {
                start_ms,
                end_exclusive_ms,
                ..
            }) => (start_ms, end_exclusive_ms),
            _ => panic!("not a period"),
        }
    }

    #[core::prelude::v1::test]
    fn a_day_is_midnight_to_midnight_in_the_zone() {
        let utc = TimeZone::UTC;
        let (s, e) = period(resolve_range("2025-03-09", "2025-03-09", &utc));
        assert_eq!(e - s, 24 * 3600 * 1000);
        let (s, e) = period(resolve_range("2025-03-01", "2025-03-03", &utc));
        assert_eq!(e - s, 3 * 24 * 3600 * 1000);
    }

    #[core::prelude::v1::test]
    fn a_day_with_a_clock_change_is_not_24_hours() {
        let zone = TimeZone::get("America/New_York").expect("zone");
        // Clocks go forward on 2025-03-09 and back on 2025-11-02.
        let (s, e) = period(resolve_range("2025-03-09", "2025-03-09", &zone));
        assert_eq!(e - s, 23 * 3600 * 1000);
        let (s, e) = period(resolve_range("2025-11-02", "2025-11-02", &zone));
        assert_eq!(e - s, 25 * 3600 * 1000);
    }

    #[core::prelude::v1::test]
    fn a_range_must_be_dates_in_order() {
        let utc = TimeZone::UTC;
        assert!(resolve_range("2025-03-10", "2025-03-09", &utc).is_none());
        assert!(resolve_range("soon", "2025-03-09", &utc).is_none());
        assert!(resolve_range("2025-3-9x", "2025-03-09", &utc).is_none());
    }

    #[core::prelude::v1::test]
    fn the_page_labels_are_all_filled() {
        let l = labels();
        let json = serde_json::to_value(&l).expect("labels");
        for (key, value) in json.as_object().expect("object") {
            assert!(
                value.as_str().is_some_and(|v| !v.is_empty()),
                "label {key} is empty"
            );
        }
        assert!(!l.lang.is_empty());
    }

    #[core::prelude::v1::test]
    fn a_dismissed_folder_dialog_starts_nothing() {
        let target = Target::Room {
            room_id: "!r:example.invalid".into(),
            name: "Room".into(),
            encrypted: false,
        };
        let request = build_request(&target, HistoryExportRange::AllAvailable, &TimeZone::UTC);
        assert!(plan(None, request.clone()).is_none());
        let planned = plan(Some(PathBuf::from("folder")), request);
        assert!(planned.is_some());
    }
}
