//! Search history: how the crawler that indexes old messages runs (this
//! device, in App settings) and what it indexes and where it stands (the
//! account, in Account settings). Core owns every value and the progress.

use gpui_kit::{
    component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, SearchCommand},
    state::{
        SearchCrawlerFailureKind, SearchCrawlerLastActiveStatus, SearchCrawlerRoomState,
        SearchCrawlerSettings, SearchCrawlerSpeed, SearchCrawlerState, SettingsPatch,
    },
};

use super::{Scope, ui};
use crate::{
    i18n::{t, tf},
    store::Store,
};

const SPEEDS: [(SearchCrawlerSpeed, &str); 3] = [
    (
        SearchCrawlerSpeed::Standard,
        "settings.searchHistorySpeedStandard",
    ),
    (SearchCrawlerSpeed::Fast, "settings.searchHistorySpeedFast"),
    (SearchCrawlerSpeed::Slow, "settings.searchHistorySpeedSlow"),
];

/// Counts of rooms per state, for the one-line summary.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub running: usize,
    pub waiting: usize,
    pub queued: usize,
    pub completed: usize,
    pub failed: usize,
}

pub(crate) fn summarize<'a>(states: impl Iterator<Item = &'a SearchCrawlerRoomState>) -> Summary {
    let mut summary = Summary::default();
    for state in states {
        match state {
            SearchCrawlerRoomState::Running { .. } => summary.running += 1,
            SearchCrawlerRoomState::WaitingForLiveSearch { .. } => summary.waiting += 1,
            SearchCrawlerRoomState::Queued => summary.queued += 1,
            SearchCrawlerRoomState::Completed { .. } => summary.completed += 1,
            SearchCrawlerRoomState::Failed { .. } => summary.failed += 1,
            SearchCrawlerRoomState::Idle => {}
        }
    }
    summary
}

/// Running rooms first, then waiting, queued, idle, failed and done; the shipped order.
fn rank(state: &SearchCrawlerRoomState) -> u8 {
    match state {
        SearchCrawlerRoomState::Running { .. } => 0,
        SearchCrawlerRoomState::WaitingForLiveSearch { .. } => 1,
        SearchCrawlerRoomState::Queued => 2,
        SearchCrawlerRoomState::Idle => 3,
        SearchCrawlerRoomState::Failed { .. } => 4,
        SearchCrawlerRoomState::Completed { .. } => 5,
    }
}

fn state_text(state: &SearchCrawlerRoomState) -> SharedString {
    match state {
        SearchCrawlerRoomState::Idle => t("settings.searchHistoryRoomIdle"),
        SearchCrawlerRoomState::Queued => t("settings.searchHistoryRoomQueued"),
        SearchCrawlerRoomState::Running { processed, indexed } => tf(
            "settings.searchHistoryRoomRunning",
            &[
                ("processed", &processed.to_string()),
                ("indexed", &indexed.to_string()),
            ],
        ),
        SearchCrawlerRoomState::WaitingForLiveSearch { processed } => tf(
            "settings.searchHistoryRoomWaitingForLiveSearch",
            &[("processed", &processed.to_string())],
        ),
        SearchCrawlerRoomState::Completed { indexed } => tf(
            "settings.searchHistoryRoomCompleted",
            &[("indexed", &indexed.to_string())],
        ),
        // The shipped client shows the failure kind as a bare token too.
        SearchCrawlerRoomState::Failed { kind } => {
            let kind = match kind {
                SearchCrawlerFailureKind::RoomNotFound => "roomNotFound",
                SearchCrawlerFailureKind::Sdk => "sdk",
                SearchCrawlerFailureKind::Decryption => "decryption",
                SearchCrawlerFailureKind::IndexUnavailable => "indexUnavailable",
            };
            format!("{} ({kind})", t("settings.searchHistoryRoomFailed")).into()
        }
    }
}

/// "just now", "5 min ago", "3 hr ago", "2 d ago".
fn age_text(elapsed_ms: u64) -> SharedString {
    let minutes = elapsed_ms / 60_000;
    let count = |id: &str, n: u64| tf(id, &[("count", &n.to_string())]);
    match minutes {
        0 => t("settings.searchHistoryActivityJustNow"),
        1..60 => count("settings.searchHistoryActivityMinutesAgo", minutes),
        60..1440 => count("settings.searchHistoryActivityHoursAgo", minutes / 60),
        _ => count("settings.searchHistoryActivityDaysAgo", minutes / 1440),
    }
}

/// The room the crawler last finished, or `None` while it has not finished one.
fn last_indexed_line(
    crawler: &SearchCrawlerState,
    label_of: impl Fn(&str) -> Option<String>,
    now_ms: u64,
) -> Option<SharedString> {
    let last = crawler
        .last_active
        .as_ref()
        .filter(|last| last.status == SearchCrawlerLastActiveStatus::Completed)?;
    let room = label_of(&last.room_id)
        .unwrap_or_else(|| t("settings.searchHistoryRoomUnknown").to_string());
    Some(tf(
        "settings.searchHistoryActivityLastIndexed",
        &[
            ("room", &room),
            ("age", &age_text(now_ms.saturating_sub(last.updated_at_ms))),
        ],
    ))
}

pub struct SearchPage {
    store: Entity<Store>,
    scope: Scope,
    _observe: Subscription,
    /// Repaints the ages, which move on without a state change.
    _clock: Task<()>,
}

impl SearchPage {
    pub fn new(store: Entity<Store>, scope: Scope, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(30))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            store,
            scope,
            _observe: observe,
            _clock: clock,
        }
    }

    fn crawler(&self, cx: &App) -> SearchCrawlerSettings {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .search_crawler
            .clone()
    }

    fn save(&self, next: SearchCrawlerSettings, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                search_crawler: Some(next),
                ..Default::default()
            },
        );
    }

    fn rebuild(&self, window: &mut Window, cx: &mut App) {
        let store = self.store.clone();
        ui::confirm(
            window,
            cx,
            t("settings.searchHistoryRebuild"),
            t("settings.searchHistoryRebuildConfirm"),
            t("settings.searchHistoryRebuild"),
            move |_, cx| {
                ui::send(
                    &store,
                    cx,
                    t("settings.searchHistoryRebuild"),
                    |request_id| CoreCommand::App(AppCommand::RebuildSearchIndex { request_id }),
                );
            },
        );
    }

    fn crawl(&self, room_id: String, start: bool, cx: &mut App) {
        let settings = self.crawler(cx);
        ui::send(
            &self.store,
            cx,
            t(if start {
                "settings.searchHistoryStartRoom"
            } else {
                "settings.searchHistoryStopRoom"
            }),
            move |request_id| {
                CoreCommand::Search(if start {
                    SearchCommand::StartHistoryCrawl {
                        request_id,
                        room_id,
                        settings,
                    }
                } else {
                    SearchCommand::StopHistoryCrawl {
                        request_id,
                        room_id,
                    }
                })
            },
        );
    }
}

impl Render for SearchPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let settings = self.crawler(cx);
        let summary = summarize(state.search_crawler.rooms.values());
        let summary_text = tf(
            "settings.searchHistoryActivitySummary",
            &[
                ("running", &summary.running.to_string()),
                ("waiting", &summary.waiting.to_string()),
                ("queued", &summary.queued.to_string()),
                ("completed", &summary.completed.to_string()),
                ("failed", &summary.failed.to_string()),
            ],
        );
        let paused = settings.speed == SearchCrawlerSpeed::Paused;
        let room_label = |room_id: &str| {
            state
                .rooms
                .iter()
                .find(|r| r.room_id == room_id)
                .map(|r| r.display_label.clone())
        };
        let last_indexed = last_indexed_line(
            &state.search_crawler,
            room_label,
            crate::composer::schedule::now_ms(),
        );
        // Paused work only waits; a running room does not.
        let busy = state.search_crawler.rooms.values().any(|room| match room {
            SearchCrawlerRoomState::Running { .. }
            | SearchCrawlerRoomState::WaitingForLiveSearch { .. } => !paused,
            SearchCrawlerRoomState::Queued => true,
            _ => false,
        });
        let speed = SPEEDS.iter().position(|(s, _)| *s == settings.speed);
        let this = cx.entity();
        let toggle = |id: &'static str,
                      label: &'static str,
                      checked: bool,
                      change: fn(&mut SearchCrawlerSettings, bool),
                      cx: &App| {
            let this = this.clone();
            ui::switch_row(
                id,
                t(label),
                None,
                checked,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        let mut next = this.crawler(cx);
                        change(&mut next, value);
                        this.save(next, cx);
                    })
                },
                cx,
            )
        };

        let mut rooms: Vec<_> = state
            .search_crawler
            .rooms
            .iter()
            .map(|(room_id, room)| {
                // The room's own label comes from Core; an unknown room says so.
                let label = state
                    .rooms
                    .iter()
                    .find(|r| &r.room_id == room_id)
                    .map(|r| r.display_label.clone())
                    .unwrap_or_else(|| t("settings.searchHistoryRoomUnknown").to_string());
                (room_id.clone(), label, room.clone())
            })
            .collect();
        rooms.sort_by(|a, b| (rank(&a.2), &a.1).cmp(&(rank(&b.2), &b.1)));

        let mut page = v_flex().gap_5();
        if self.scope == Scope::App {
            let speeds = cx.entity();
            page = page.child(
                ui::section(t("settings.searchHistory"), cx)
                    .child(ui::field_name(t("settings.searchHistorySpeed"), cx))
                    .child(ui::segmented(
                        "crawler-speed",
                        SPEEDS.iter().enumerate().map(|(index, (_, id))| {
                            if Some(index) == speed {
                                SharedString::from(format!(
                                    "{} · {}",
                                    t(id),
                                    t("settings.searchHistorySpeedCurrent")
                                ))
                            } else {
                                t(id)
                            }
                        }),
                        speed,
                        move |index, _, cx| {
                            speeds.update(cx, |this, cx| {
                                let mut next = this.crawler(cx);
                                next.speed = SPEEDS[index].0;
                                this.save(next, cx);
                            })
                        },
                        cx,
                    ))
                    .child(ui::field_name(t("settings.searchHistoryBudget"), cx))
                    .child(
                        Button::new("crawler-pause")
                            .outline()
                            .w_full()
                            .label(t(if paused {
                                "settings.searchHistoryResume"
                            } else {
                                "settings.searchHistoryPause"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut next = this.crawler(cx);
                                next.speed = if paused {
                                    SearchCrawlerSpeed::Standard
                                } else {
                                    SearchCrawlerSpeed::Paused
                                };
                                this.save(next, cx);
                            })),
                    )
                    .child(crate::ui::muted(
                        t("settings.searchHistoryBudgetDescription"),
                        cx,
                    ))
                    .child(crate::ui::muted(summary_text, cx))
                    .when_some(last_indexed.clone(), |this, line| {
                        this.child(crate::ui::muted(line, cx))
                    }),
            );
        } else {
            let progress = tf(
                if paused {
                    "settings.searchHistoryPausedProgress"
                } else {
                    "settings.searchHistoryIndexingProgress"
                },
                &[
                    ("completed", &summary.completed.to_string()),
                    ("total", &rooms.len().to_string()),
                ],
            );
            page = page
                .child(
                    ui::section(t("settings.searchHistory"), cx)
                        .child(ui::field_name(t("settings.searchHistoryCrawler"), cx))
                        .child(
                            h_flex().w_full().child(
                                Button::new("rebuild-index")
                                    .w_full()
                                    .outline()
                                    .text_color(cx.theme().danger)
                                    .label(t("settings.searchHistoryRebuild"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.rebuild(window, cx)),
                                    ),
                            ),
                        ),
                )
                .child(
                    ui::section(t("settings.searchHistoryActivity"), cx)
                        .gap_2()
                        .child(crate::ui::muted(progress, cx))
                        .child(crate::ui::muted(summary_text, cx))
                        .when(!busy, |this| {
                            this.child(crate::ui::muted(
                                last_indexed
                                    .unwrap_or_else(|| t("settings.searchHistoryActivityIdle")),
                                cx,
                            ))
                        })
                        .child(crate::ui::muted(
                            t("settings.searchHistoryActivityHint"),
                            cx,
                        ))
                        .child(crate::ui::muted(t("indexing.roomHelp"), cx)),
                )
                .child(
                    v_flex()
                        .gap_3()
                        .child(toggle(
                            "crawler-captions",
                            "settings.searchHistoryIncludeCaptions",
                            settings.include_media_captions,
                            |s, v| s.include_media_captions = v,
                            cx,
                        ))
                        .child(toggle(
                            "crawler-filenames",
                            "settings.searchHistoryIncludeFilenames",
                            settings.include_filenames,
                            |s, v| s.include_filenames = v,
                            cx,
                        )),
                )
                .when(!rooms.is_empty(), |this| {
                    let rows = rooms
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (room_id, label, room))| {
                            let running = matches!(
                                room,
                                SearchCrawlerRoomState::Running { .. }
                                    | SearchCrawlerRoomState::Queued
                            );
                            let reindex = matches!(room, SearchCrawlerRoomState::Completed { .. });
                            let waiting =
                                matches!(room, SearchCrawlerRoomState::WaitingForLiveSearch { .. });
                            let action = if running {
                                Some("settings.searchHistoryStopRoom")
                            } else if reindex {
                                Some("settings.searchHistoryReindexRoom")
                            } else if waiting {
                                None
                            } else {
                                Some("settings.searchHistoryStartRoom")
                            };
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().text_sm().truncate().child(label.clone()))
                                        .child(crate::ui::muted(state_text(&room), cx)),
                                )
                                .when_some(action, |this, action| {
                                    this.child(
                                        Button::new(("crawl-room", ix))
                                            .small()
                                            .outline()
                                            .label(t(action))
                                            .tooltip(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.crawl(room_id.clone(), !running, cx)
                                            })),
                                    )
                                })
                        });
                    this.child(
                        ui::section(t("settings.searchHistoryRoomStatus"), cx)
                            .gap_2()
                            .children(rows),
                    )
                });
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn rooms_are_counted_by_state() {
        let states = [
            SearchCrawlerRoomState::Idle,
            SearchCrawlerRoomState::Queued,
            SearchCrawlerRoomState::Running {
                processed: 3,
                indexed: 1,
            },
            SearchCrawlerRoomState::WaitingForLiveSearch { processed: 4 },
            SearchCrawlerRoomState::Completed { indexed: 9 },
            SearchCrawlerRoomState::Completed { indexed: 2 },
        ];
        assert_eq!(
            summarize(states.iter()),
            Summary {
                running: 1,
                waiting: 1,
                queued: 1,
                completed: 2,
                failed: 0
            }
        );
    }

    #[core::prelude::v1::test]
    fn ages_step_from_minutes_to_days() {
        assert_eq!(age_text(59_999), t("settings.searchHistoryActivityJustNow"));
        assert_eq!(
            age_text(60_000),
            tf(
                "settings.searchHistoryActivityMinutesAgo",
                &[("count", "1")]
            )
        );
        assert_eq!(
            age_text(3_600_000),
            tf("settings.searchHistoryActivityHoursAgo", &[("count", "1")])
        );
        assert_eq!(
            age_text(48 * 3_600_000),
            tf("settings.searchHistoryActivityDaysAgo", &[("count", "2")])
        );
    }

    #[core::prelude::v1::test]
    fn only_a_finished_room_is_reported_as_last_indexed() {
        use koushi_gpui_bridge::state::SearchCrawlerLastActive;
        let mut crawler = SearchCrawlerState::default();
        assert!(last_indexed_line(&crawler, |_| None, 0).is_none());
        let last = |status| SearchCrawlerLastActive {
            room_id: "!r:example.invalid".into(),
            updated_at_ms: 0,
            status,
            processed: 1,
            indexed: 1,
        };
        crawler.last_active = Some(last(SearchCrawlerLastActiveStatus::Running));
        assert!(last_indexed_line(&crawler, |_| None, 0).is_none());
        crawler.last_active = Some(last(SearchCrawlerLastActiveStatus::Completed));
        let line = last_indexed_line(&crawler, |_| Some("Room 1".into()), 0).unwrap();
        assert!(line.contains("Room 1"));
    }

    #[core::prelude::v1::test]
    fn a_running_room_sorts_before_a_finished_one() {
        assert!(
            rank(&SearchCrawlerRoomState::Running {
                processed: 0,
                indexed: 0
            }) < rank(&SearchCrawlerRoomState::Completed { indexed: 0 })
        );
    }
}
