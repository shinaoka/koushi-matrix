//! Non-quote display jobs share the account ledger. Only the service publishes
//! worker results. In particular a cancelled worker cannot update AppState.
use super::*;
use crate::display_demand::{Rendition, WorkKey};
use koushi_state::{OperationFailureKind, TimelineMediaDownloadState as MediaState};

/// Parse a canonical base-10 non-negative slot index (`"0"`, `"1"`, `"2"`, ...).
///
/// Rejects non-canonical spellings accepted by `usize::from_str` (leading
/// zeros such as `"00"` or `"01"`, leading `"+"` signs, etc.) so every
/// occurrence has a single ledger slot identity and cannot alias another slot.
fn parse_canonical_slot_index(suffix: &str) -> Option<usize> {
    if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if suffix.len() > 1 && suffix.starts_with('0') {
        return None;
    }
    suffix.parse::<usize>().ok()
}

impl DisplaySourceMirror {
    pub(super) fn validate_display_slot(
        &self,
        timeline: &TimelineKey,
        entry: &DemandEntry,
    ) -> SourceValidity {
        let source = &entry.source;
        let quote = entry.purpose == DisplayPurpose::QuoteThumbnail;
        let snapshot = self.snapshots.as_ref().map(|rx| rx.borrow());
        let state = snapshot.as_ref().map(|snapshot| &snapshot.state);
        let id = source.event_id.as_str();

        // Gallery previews are validated against the room gallery projection,
        // which also holds items outside the loaded timeline window.
        if entry.purpose == DisplayPurpose::GalleryPreview {
            let valid = entry.slot.row == id
                && entry.slot.slot == "gallery"
                && state
                    .and_then(|state| state.media_gallery.rooms.get(timeline.room_id()))
                    .and_then(|items| items.iter().find(|item| item.event_id == id))
                    .is_some_and(|item| {
                        source.revision
                            == crate::display_demand::display_source_revision(
                                &item.media.source.mxc_uri,
                            )
                    });
            return if valid {
                SourceValidity::Valid
            } else {
                SourceValidity::Unauthorized
            };
        }

        let Some(mirror) = self.timeline(timeline) else {
            return SourceValidity::Unknown;
        };
        if mirror.degraded && !quote {
            return SourceValidity::Unknown;
        }
        let Some(row) = mirror.rows.iter().find(|r| r.row == entry.slot.row) else {
            return if quote && mirror.degraded {
                SourceValidity::Valid
            } else {
                SourceValidity::Unknown
            };
        };
        let slot = entry.slot.slot.as_str();
        let indexed = |prefix: &str| {
            slot.strip_prefix(prefix)
                .and_then(parse_canonical_slot_index)
        };
        let valid = match entry.purpose {
            DisplayPurpose::QuoteThumbnail
            | DisplayPurpose::InlineMedia
            | DisplayPurpose::FilePreview => {
                let (expected, name) = if quote && slot == "composer" {
                    (&row.own, "composer")
                } else if quote {
                    (&row.quote, "quote")
                } else if row.is_file {
                    (&row.own, "file")
                } else {
                    (&row.own, "inline")
                };
                if slot != name
                    || (!quote && row.is_file != (entry.purpose == DisplayPurpose::FilePreview))
                {
                    return SourceValidity::Unauthorized;
                }
                let Some(expected) = expected.as_ref().filter(|s| s.event_id == id) else {
                    return SourceValidity::Unknown;
                };
                if !quote
                    && ((!row.is_file && expected.facts.shape == MediaShape::Other)
                        || (row.is_file
                            && expected.facts.declared_size.is_none_or(|size| {
                                size > crate::display_demand::PDF_AUTO_THUMBNAIL_MAX_BYTES
                            })))
                {
                    return SourceValidity::Unauthorized;
                }
                if expected.revision != source.revision {
                    return SourceValidity::Replaced;
                }
                true
            }
            DisplayPurpose::Avatar => {
                let profile = row
                    .sender
                    .as_ref()
                    .and_then(|sender| state?.profile.users.get(sender)?.avatar.as_ref());
                slot == "avatar"
                    && source.revision == 0
                    && row
                        .avatar
                        .as_deref()
                        .or_else(|| profile.map(|a| a.mxc_uri.as_str()))
                        .is_some_and(|uri| id.strip_prefix("avatar:") == Some(uri))
            }
            DisplayPurpose::ReceiptImage => {
                let receipt = indexed("receipt:").and_then(|index| {
                    use koushi_protocol::ids::TimelineKind;
                    let signals = state?.live_signals.rooms.get(timeline.room_id())?;
                    let receipts = match &timeline.kind {
                        TimelineKind::Room { .. } => &signals.receipts_by_event,
                        TimelineKind::Focused { event_id, .. } => {
                            signals.focused_receipts_by_event.get(event_id)?
                        }
                        TimelineKind::Thread { root_event_id, .. } => {
                            signals.thread_receipts_by_event.get(root_event_id)?
                        }
                    };
                    receipts.get(&row.row)?.readers.get(index)?.avatar.as_ref()
                });
                source.revision == 0
                    && receipt
                        .is_some_and(|a| id.strip_prefix("avatar:") == Some(a.mxc_uri.as_str()))
            }
            DisplayPurpose::LinkPreview => {
                source.revision == 0
                    && indexed("link:")
                        .and_then(|index| row.links.get(index)?.as_deref())
                        .is_some_and(|uri| id.strip_prefix("link:") == Some(uri))
            }
            DisplayPurpose::ProviderGif => {
                let Some(url) = id.strip_prefix("gif:") else {
                    return SourceValidity::Unauthorized;
                };
                source.revision == 0
                    && indexed("gif:")
                        .and_then(|index| row.gifs.get(index))
                        .filter(|gif| gif.url == url)
                        .is_some_and(|gif| {
                            state.is_some_and(|state| {
                                let settings = state.settings.values.gif_picker;
                                settings.enabled
                                    && settings.provider == gif.provider
                                    && crate::gif_provider::shared_gif_provider(settings.provider)
                                        .is_allowed_media_url(&gif.url)
                            })
                        })
            }
            DisplayPurpose::ImagePackEmoji => {
                let Some(mxc) = id.strip_prefix("emoji:") else {
                    return SourceValidity::Unauthorized;
                };
                let exact_occurrence = if let Some(index) = indexed("body:") {
                    row.body_emojis.get(index).is_some_and(|found| found == mxc)
                } else if let Some(index) = indexed("quote:emoji:") {
                    row.quote_emojis
                        .get(index)
                        .is_some_and(|found| found == mxc)
                } else if let Some(key) = slot.strip_prefix("reaction:") {
                    key.starts_with("mxc://")
                        && key == mxc
                        && row.reaction_keys.iter().any(|reaction| reaction == key)
                } else {
                    false
                };
                source.revision == 0
                    && koushi_state::validate_mxc_uri(mxc).is_ok()
                    && exact_occurrence
            }
            DisplayPurpose::GalleryPreview => unreachable!("handled above"),
        };
        if !valid {
            SourceValidity::Unauthorized
        } else if row.redacted {
            SourceValidity::Redacted
        } else {
            SourceValidity::Valid
        }
    }
}

/// Keeping the physical file/thumbnail alive is part of the publication.
/// Dropping a stale report drops the hold without a second command.
pub(crate) struct DisplayPublication {
    pub(crate) state: MediaState,
    pub(crate) _hold: Box<dyn Send + Sync>,
}

impl std::fmt::Debug for DisplayPublication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DisplayPublication(..)")
    }
}

type Entries = BTreeMap<String, MediaState>;

#[derive(Default, Debug)]
pub(super) struct DisplayResources {
    jobs: BTreeMap<JobId, (TimelineKey, WorkKey)>,
    publications: BTreeMap<WorkKey, DisplayPublication>,
    sent: BTreeMap<String, (TimelineKey, Entries)>,
}

impl DisplayJobTicket {
    pub(crate) fn publish(mut self, publication: DisplayPublication, bytes: u64, digest: u64) {
        if let Some(reporter) = self.reporter.take() {
            let _ = reporter.send(JobReport {
                session_epoch: self.session_epoch,
                job: self.job,
                outcome: TaskOutcome::Published { bytes, digest },
                publication: Some(publication),
            });
        }
    }
}

impl DisplayDemandCore {
    pub(super) fn start_resource(
        &mut self,
        job: JobId,
        work: WorkKey,
        commands: &mut Vec<DisplayExecutorCommand>,
    ) {
        let key = self
            .ledger
            .display_grants()
            .find(|(_, w)| **w == work)
            .map(|(key, _)| key.clone());
        let Some(key) = key else {
            self.ledger.complete_task(job, TaskOutcome::Cancelled);
            return;
        };
        self.resources.jobs.insert(job, (key.clone(), work.clone()));
        commands.push(DisplayExecutorCommand::Fetch {
            key,
            work,
            ticket: DisplayJobTicket {
                session_epoch: self.session_epoch,
                job,
                reporter: Some(self.reporter.clone()),
            },
        });
    }

    pub(super) fn cancel_resource(&self, job: JobId, commands: &mut Vec<DisplayExecutorCommand>) {
        if let Some((key, _)) = self.resources.jobs.get(&job) {
            commands.push(DisplayExecutorCommand::Stop {
                key: key.clone(),
                job,
            });
        }
    }

    pub(super) fn finish_resource(&mut self, report: JobReport) -> Vec<DisplayExecutorCommand> {
        let Some((key, work)) = self.resources.jobs.remove(&report.job) else {
            return self.task_settled(report.job, report.outcome);
        };
        self.ledger.revalidate_display(&self.mirror);
        let mut commands = vec![DisplayExecutorCommand::Stop {
            key,
            job: report.job,
        }];
        if self.ledger.complete_task(report.job, report.outcome)
            && let Some(publication) = report.publication
            && self.ledger.cache_digest(&work).is_some()
        {
            self.resources.publications.insert(work, publication);
        }
        commands.extend(self.drain());
        commands
    }

    pub(super) fn reconcile_resources(&mut self, commands: &mut Vec<DisplayExecutorCommand>) {
        self.ledger.forget_unused_display_entries();
        self.resources
            .publications
            .retain(|work, _| self.ledger.cache_digest(work).is_some());
        let mut next: BTreeMap<String, (TimelineKey, Entries)> = BTreeMap::new();
        for (timeline, work) in self.ledger.display_grants() {
            if work.rendition.is_quote() {
                continue;
            }
            let state = if self.ledger.is_ready(work) {
                let Some(publication) = self.resources.publications.get(work) else {
                    continue;
                };
                publication.state.clone()
            } else if self.ledger.is_deferred(work) || self.ledger.job_of(work).is_some() {
                continue;
            } else {
                MediaState::Failed {
                    failure_kind: OperationFailureKind::Sdk,
                }
            };
            let id = if matches!(work.rendition, Rendition::Thumbnail | Rendition::GifRemote)
                && work.source.revision == 0
            {
                work.source.event_id.clone()
            } else {
                format!("{}:{}", work.source.event_id, work.source.revision)
            };
            next.entry(timeline.room_id().to_owned())
                .or_insert_with(|| (timeline.clone(), Entries::new()))
                .1
                .insert(id, state);
        }
        for (room, (key, entries)) in &next {
            if self
                .resources
                .sent
                .get(room)
                .is_none_or(|(_, old)| old != entries)
            {
                commands.push(DisplayExecutorCommand::ReplaceMedia {
                    key: key.clone(),
                    entries: entries.clone(),
                });
            }
        }
        for (room, (key, _)) in &self.resources.sent {
            if !next.contains_key(room) {
                commands.push(DisplayExecutorCommand::ReplaceMedia {
                    key: key.clone(),
                    entries: Entries::new(),
                });
            }
        }
        self.resources.sent = next;
    }

    pub(super) fn carry_resource_jobs(&self) -> impl Iterator<Item = &JobId> {
        self.resources.jobs.keys()
    }
}
