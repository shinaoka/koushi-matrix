//! Headless assertions run unchanged against every adapter. An adapter
//! implements [`Driver`]; the shared [`Engine`] provides the reference
//! behaviour and adapters may layer framework-specific input simulation on
//! top (documented in the adapter README).

use crate::composer::Input;
use crate::engine::{Command, Engine, SEED};
use crate::timeline::TimelineEvent;

pub trait Driver {
    fn engine(&mut self) -> &mut Engine;
    /// Hook so an adapter can pump its own event loop after each command.
    fn settle(&mut self) {}
    fn send(&mut self, c: Command) {
        self.engine().dispatch(c);
        self.settle();
    }
}

pub struct Report {
    pub name: &'static str,
    pub result: Result<(), String>,
}

macro_rules! ensure {
    ($c:expr, $($m:tt)*) => { if !$c { return Err(format!($($m)*)); } };
}

pub fn run_all(d: &mut dyn Driver) -> Vec<Report> {
    let cases: [(&'static str, fn(&mut dyn Driver) -> Result<(), String>); 7] = [
        ("scroll_anchor_history_prepend", anchor_prepend),
        ("scroll_anchor_image_and_decrypt", anchor_image_decrypt),
        ("bottom_follow", bottom_follow),
        ("ime_confirm_never_sends", ime_confirm),
        ("draft_isolation_delayed_and_switch", draft_isolation),
        ("pdf_anchor_roundtrip", pdf_roundtrip),
        ("thread_view_follows_updates", thread_view),
    ];
    cases
        .into_iter()
        .map(|(name, f)| Report { name, result: f(d) })
        .collect()
}

fn fresh(d: &mut dyn Driver) {
    *d.engine() = Engine::new(900.0, 700.0);
}

fn anchor_prepend(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    d.send(Command::Scroll { y: 200_000.0 });
    let before = d.engine().snapshot().anchor.ok_or("no anchor")?;
    let old = crate::dataset::messages(SEED + 1, 20_000, 50);
    d.send(Command::Timeline(TimelineEvent::PrependHistory(old)));
    let after = d.engine().snapshot().anchor.ok_or("no anchor")?;
    ensure!(
        before.id == after.id,
        "anchor id {} -> {}",
        before.id,
        after.id
    );
    ensure!(
        (before.offset - after.offset).abs() < 0.01,
        "offset drift {}",
        after.offset - before.offset
    );
    Ok(())
}

fn anchor_image_decrypt(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    d.send(Command::Scroll { y: 100_000.0 });
    let before = d.engine().snapshot().anchor.ok_or("no anchor")?;
    // Update messages above the reading position.
    let above: Vec<u64> = d
        .engine()
        .timeline
        .items
        .iter()
        .map(|m| m.id)
        .take(2000)
        .collect();
    for id in above {
        let ev = match d.engine().timeline.items[id as usize].body {
            crate::dataset::Body::Image { size: None } => {
                Some(crate::timeline::Timeline::image_event(SEED, id))
            }
            crate::dataset::Body::Encrypted => Some(TimelineEvent::ReplaceDecrypted {
                id,
                text: crate::dataset::decrypted_text(id),
            }),
            _ => None,
        };
        if let Some(ev) = ev {
            d.send(Command::Timeline(ev));
        }
    }
    let after = d.engine().snapshot().anchor.ok_or("no anchor")?;
    ensure!(
        before.id == after.id && (before.offset - after.offset).abs() < 0.01,
        "anchor moved {before:?} -> {after:?}"
    );
    ensure!(
        d.engine().max_drift < 0.01,
        "max drift {}",
        d.engine().max_drift
    );
    Ok(())
}

fn bottom_follow(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    let n = d.engine().timeline.items.len() as u64;
    d.send(Command::Timeline(TimelineEvent::Append(
        crate::dataset::message(SEED, n),
    )));
    ensure!(d.engine().snapshot().follow_bottom, "follow lost at bottom");
    ensure!(
        d.engine().snapshot().visible.last() == Some(&n),
        "new message not visible"
    );
    d.send(Command::Scroll { y: 50_000.0 });
    ensure!(
        !d.engine().snapshot().follow_bottom,
        "follow kept after scrolling up"
    );
    let a = d.engine().snapshot().anchor;
    d.send(Command::Timeline(TimelineEvent::Append(
        crate::dataset::message(SEED, n + 1),
    )));
    ensure!(
        d.engine().snapshot().anchor == a,
        "append moved reading position"
    );
    Ok(())
}

fn ime_confirm(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    let r = 0;
    for i in [
        Input::Preedit("にほん".into()),
        Input::Enter { shift: false },
    ] {
        d.send(Command::Input { room: r, input: i });
    }
    let s = d.engine().snapshot();
    ensure!(s.sent.is_empty(), "IME confirmation sent a message");
    ensure!(s.draft.text == "にほん", "draft {:?}", s.draft.text);
    d.send(Command::Input {
        room: r,
        input: Input::Enter { shift: false },
    });
    d.send(Command::Input {
        room: r,
        input: Input::Enter { shift: false },
    });
    let s = d.engine().snapshot();
    ensure!(
        s.sent.len() == 1 && s.sent[0].text == "にほん",
        "send count {}",
        s.sent.len()
    );
    Ok(())
}

fn draft_isolation(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    d.send(Command::Input {
        room: 0,
        input: Input::Insert("draft A".into()),
    });
    d.send(Command::Input {
        room: 0,
        input: Input::InsertMention {
            user: "山田".into(),
        },
    });
    d.send(Command::SwitchRoom(1));
    // A delayed commit from room 0's IME arrives after switching.
    d.send(Command::Input {
        room: 0,
        input: Input::CommitPreedit("遅延".into()),
    });
    d.send(Command::Input {
        room: 1,
        input: Input::Insert("draft B".into()),
    });
    ensure!(
        d.engine().snapshot().draft.text == "draft B",
        "room 1 draft leaked"
    );
    d.send(Command::SwitchRoom(0));
    let t = d.engine().snapshot().draft;
    ensure!(
        t.text == "draft A@山田 遅延" && t.mentions == ["山田"],
        "room 0 draft {t:?}"
    );
    ensure!(d.engine().snapshot().sent.is_empty(), "unexpected send");
    Ok(())
}

fn pdf_roundtrip(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    d.send(Command::PdfZoom(1.5));
    let (pw, ph, top) = {
        let r = &d.engine().review;
        (r.page_w(), r.page_h(), r.page_top(3))
    };
    d.send(Command::PdfSelect {
        x0: pw * 0.2,
        y0: top + ph * 0.3,
        x1: pw * 0.6,
        y1: top + ph * 0.45,
    });
    d.send(Command::PdfComment {
        text: "凡例の位置を修正".into(),
    });
    let id = d.engine().review.comments.first().ok_or("no comment")?.id;
    let orig = d.engine().review.comments[0].rect;
    d.send(Command::PdfResize { w: 900.0, h: 600.0 });
    d.send(Command::PdfZoom(0.8));
    d.send(Command::PdfReopen);
    d.send(Command::PdfGoto { id });
    let r = &d.engine().review;
    let v = r.view_rect(&r.comments[0]);
    ensure!(
        r.comments[0].rect == orig && r.comments[0].page == 3,
        "anchor changed"
    );
    let (cx, cy) = (v.x + v.w / 2.0, v.y + v.h / 2.0);
    ensure!(
        cy > 0.0 && cy < r.viewport_h,
        "highlight off-screen: y={cy}"
    );
    ensure!(
        (cx / r.page_w() - 0.4).abs() < 1e-3,
        "x centre drift {}",
        cx / r.page_w()
    );
    ensure!(r.highlighted == Some(id), "not highlighted");
    Ok(())
}

fn thread_view(d: &mut dyn Driver) -> Result<(), String> {
    fresh(d);
    let root = d
        .engine()
        .timeline
        .items
        .iter()
        .find_map(|m| m.thread_root)
        .ok_or("dataset has no thread replies")?;
    d.send(Command::OpenThread(root));
    let t = d.engine().snapshot().thread;
    ensure!(t.first() == Some(&root), "root not first: {t:?}");
    ensure!(t.len() >= 2, "thread has no reply");
    let n = d.engine().timeline.items.len() as u64;
    let mut reply = crate::dataset::message(SEED, n);
    reply.thread_root = Some(root);
    d.send(Command::Timeline(TimelineEvent::Append(reply)));
    let t2 = d.engine().snapshot().thread;
    ensure!(
        t2.len() == t.len() + 1 && t2.last() == Some(&n),
        "late reply missing"
    );
    d.send(Command::CloseThread);
    ensure!(d.engine().snapshot().thread.is_empty(), "thread not closed");
    Ok(())
}
