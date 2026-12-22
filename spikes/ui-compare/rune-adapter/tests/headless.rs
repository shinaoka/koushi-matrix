use compare_core::conformance::{self, Driver};
use compare_core::engine::{Command, Engine};
use compare_core::timeline::TimelineEvent;
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};
use rune_adapter::{State, view};

fn runtime() -> Runtime<State> {
    let mut rt = Runtime::new(
        State::new(840.0, 760.0),
        view,
        (1280.0, 800.0),
        Env::new(true, 2.0),
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

struct RuneDriver(Runtime<State>);
impl Driver for RuneDriver {
    fn engine(&mut self) -> &mut Engine {
        &mut self.0.state.engine
    }
    fn send(&mut self, c: Command) {
        // Through the adapter so the row-key cache and the UI see the change.
        self.0.update(|s, _| s.dispatch(c));
        self.0.frame(1.0 / 60.0);
    }
}

#[test]
fn shared_conformance_suite() {
    let mut d = RuneDriver(runtime());
    let fails: Vec<_> = conformance::run_all(&mut d)
        .into_iter()
        .filter_map(|r| r.result.err().map(|e| format!("{}: {e}", r.name)))
        .collect();
    assert!(fails.is_empty(), "{fails:#?}");
}

/// Pixel position of a message row relative to the timeline viewport top, as
/// laid out by Rune itself (not the shared height model).
fn row_top(rt: &Runtime<State>, id: u64) -> Option<f32> {
    let vp = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("timeline"))?;
    let row = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(&format!("m{id}")))?;
    Some(row.rect[1] - vp.rect[1])
}

fn first_visible(rt: &Runtime<State>) -> Option<(u64, f32)> {
    rt.elements()
        .into_iter()
        .filter_map(|e| {
            let id: u64 = e.key.as_deref()?.strip_prefix('m')?.parse().ok()?;
            Some((id, row_top(rt, id)?, e.rect[3]))
        })
        .filter(|(_, top, h)| top + h > 0.0)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .map(|(id, top, _)| (id, top))
}

#[test]
fn framework_measured_anchor_drift_on_prepend() {
    let mut rt = runtime();
    let (x, y) = rt.find("timeline").expect("timeline");
    for _ in 0..40 {
        rt.pointer_move(x, y);
        rt.wheel_xy(x, y, 0.0, 400.0);
        rt.frame(1.0 / 60.0);
    }
    let before = first_visible(&rt).expect("visible row");
    let older = compare_core::dataset::messages(1, 20_000, 50);
    rt.update(|s, _| s.dispatch(Command::Timeline(TimelineEvent::PrependHistory(older))));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let after = row_top(&rt, before.0).expect("anchor row still mounted");
    let drift = (after - before.1).abs();
    eprintln!(
        "RUNE anchor drift after prepend: {drift:.2}px (id {})",
        before.0
    );
    assert!(drift < 1.0, "drift {drift}");
}

fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn focus_composer(rt: &mut Runtime<State>) {
    let (x, y) = rt.find("composer").expect("composer");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn enter_during_composition_never_sends_and_later_enter_sends_once() {
    let mut rt = runtime();
    focus_composer(&mut rt);
    rt.ime(Ime::Preedit("にほん".into(), Some((0, 9)), Vec::new()));
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Enter);
    assert!(
        rt.state.engine.composer.sent.is_empty(),
        "Enter during composition sent"
    );
    rt.ime(Ime::Commit("日本".into()));
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.engine.composer.sent.is_empty(),
        "commit alone sent"
    );
    press(&mut rt, Key::Enter);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.engine.composer.sent.len(), 1);
    assert_eq!(rt.state.engine.composer.sent[0].text, "日本");
}

/// FINDING (documented, not a pass): a Commit and an Enter key event delivered
/// in the same event batch send the message. Whether real macOS/Windows IMEs
/// ever deliver that sequence must be confirmed manually (issue #2566 manual
/// checks); the product needs a guard if they do.
#[test]
fn finding_commit_and_enter_in_same_batch_sends() {
    let mut rt = runtime();
    focus_composer(&mut rt);
    rt.ime(Ime::Preedit("にほん".into(), Some((0, 9)), Vec::new()));
    rt.frame(1.0 / 60.0);
    rt.ime(Ime::Commit("日本".into()));
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.engine.composer.sent.len(),
        1,
        "behaviour changed: re-evaluate finding"
    );
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn pdf_review_flow_zoom_select_comment_goto() {
    let mut rt = runtime();
    rt.update(|s, _| rune_adapter::open_pdf(s));
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    // Drag a rectangle on page 1 (pixel coordinates in window space).
    let pg = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("pg0"))
        .expect("page 0 mounted");
    let [px, py, pw, ph] = pg.rect;
    let (x0, y0, x1, y1) = (px + pw * 0.2, py + ph * 0.3, px + pw * 0.6, py + ph * 0.45);
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x0, y0);
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x1, y1);
    rt.frame(1.0 / 60.0);
    let sel = rt.state.engine.pending_selection.expect("selection");
    assert_eq!(sel.0, 0);
    assert!(
        (sel.1.x - 0.2).abs() < 0.02 && (sel.1.y - 0.3).abs() < 0.02,
        "rect {:?}",
        sel.1
    );
    // Japanese comment through the IME path.
    let (cx, cy) = rt.find("comment").expect("comment field");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.ime(Ime::Preedit("ずひょう".into(), Some((0, 12)), Vec::new()));
    rt.ime(Ime::Commit("図表の凡例".into()));
    rt.frame(1.0 / 60.0);
    click_key(&mut rt, "add-comment");
    click_key(&mut rt, "zoom-in");
    assert!(
        rt.state.engine.review.zoom > 1.2,
        "zoom {}",
        rt.state.engine.review.zoom
    );
    assert_eq!(rt.state.engine.review.comments.len(), 1);
    assert_eq!(rt.state.engine.review.comments[0].text, "図表の凡例");
    // Resize, reopen, navigate back.
    rt.update(|s, _| {
        s.engine.dispatch(Command::PdfResize { w: 900.0, h: 600.0 });
        s.engine.dispatch(Command::PdfReopen);
    });
    rt.frame(1.0 / 60.0);
    click_key(&mut rt, "cm1");
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    let hl = rt.state.engine.review.highlighted.expect("highlighted");
    assert_eq!(hl, 1);
    let c = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("c1"))
        .expect("highlight mounted");
    let vp = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("pdf-vp"))
        .unwrap();
    let cy = c.rect[1] + c.rect[3] / 2.0;
    eprintln!(
        "RUNE pdf highlight centre y={cy:.1} viewport=[{:.1},{:.1}]",
        vp.rect[1],
        vp.rect[1] + vp.rect[3]
    );
    assert!(
        cy > vp.rect[1] && cy < vp.rect[1] + vp.rect[3],
        "highlight outside viewport"
    );
    let rast = rt.state.pdf.as_ref().unwrap().rasterised.get();
    eprintln!("RUNE pdf pages rasterised: {rast}");
}

#[test]
fn thread_pane_opens_from_reply_and_mention_inserts() {
    let mut rt = runtime();
    let (x, y) = rt.find("timeline").expect("timeline");
    let mut target = None;
    for _ in 0..80 {
        rt.pointer_move(x, y);
        rt.wheel_xy(x, y, 0.0, 200.0);
        rt.frame(1.0 / 60.0);
        target = rt.elements().into_iter().find_map(|e| {
            if e.rect[1] < 20.0 || e.rect[1] + e.rect[3] > 700.0 {
                return None;
            }
            let id: u64 = e.key.as_deref()?.strip_prefix('m')?.parse().ok()?;
            rt.state
                .engine
                .timeline
                .items
                .iter()
                .find(|m| m.id == id)?
                .thread_root
                .map(|_| e.key.clone().unwrap())
        });
        if target.is_some() {
            break;
        }
    }
    let key = target.expect("a reply row became visible");
    eprintln!(
        "target {key} at {:?}, root={:?}",
        rt.find(&key),
        rt.state.engine.thread_root
    );
    click_key(&mut rt, &key);
    eprintln!("after click root={:?}", rt.state.engine.thread_root);
    let thread = rt.state.engine.snapshot().thread;
    assert!(thread.len() >= 2, "thread {thread:?}");
    let has_thread_rows = rt
        .elements()
        .into_iter()
        .any(|e| e.key.as_deref() == Some(&format!("t{}", thread[0])));
    assert!(has_thread_rows, "thread pane did not render the root");
    click_key(&mut rt, "mention-山田");
    assert_eq!(rt.state.engine.composer.current_draft().mentions, ["山田"]);
    assert_eq!(rt.state.edit.text, "@山田 ");
}

/// Quantifies how far the shared height model is from Rune's real layout.
/// GPUI Kit's virtual list consumes exactly such a model, so this bounds the
/// per-row error an app-supplied height would carry.
#[test]
fn height_model_vs_rune_measured_layout() {
    let mut rt = runtime();
    let (x, y) = rt.find("timeline").unwrap();
    for _ in 0..30 {
        rt.pointer_move(x, y);
        rt.wheel_xy(x, y, 0.0, 300.0);
        rt.frame(1.0 / 60.0);
    }
    let vp = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("timeline"))
        .unwrap();
    let width = vp.rect[2];
    let mut errs = vec![];
    for e in rt.elements() {
        let Some(id) = e
            .key
            .as_deref()
            .and_then(|k| k.strip_prefix('m'))
            .and_then(|k| k.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(m) = rt.state.engine.timeline.items.iter().find(|m| m.id == id) else {
            continue;
        };
        if matches!(m.body, compare_core::dataset::Body::Text(_)) {
            errs.push((e.rect[3] - m.height(width)).abs());
        }
    }
    assert!(!errs.is_empty());
    errs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = errs.iter().sum::<f32>() / errs.len() as f32;
    eprintln!(
        "HEIGHT-MODEL text rows n={} mean_abs_err={mean:.1}px max={:.1}px",
        errs.len(),
        errs.last().unwrap()
    );
}

#[test]
fn delayed_image_sizing_decodes_visible_rows_without_anchor_drift() {
    use std::sync::atomic::Ordering;
    let mut rt = runtime();
    let (x, y) = rt.find("timeline").unwrap();
    for _ in 0..40 {
        rt.pointer_move(x, y);
        rt.wheel_xy(x, y, 0.0, 300.0);
        rt.frame(1.0 / 60.0);
    }
    let before = first_visible(&rt).expect("visible");
    let pending: Vec<u64> = rt.state.engine.timeline.pending_images();
    let d0 = rune_adapter::DECODES.load(Ordering::SeqCst);
    // Size every pending image (above and below the reading position).
    for id in pending {
        let ev = compare_core::timeline::Timeline::image_event(compare_core::engine::SEED, id);
        rt.update(|s, _| s.dispatch(Command::Timeline(ev)));
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let after = row_top(&rt, before.0).expect("anchor row mounted");
    let decodes = rune_adapter::DECODES.load(Ordering::SeqCst) - d0;
    eprintln!(
        "RUNE image sizing: decodes={decodes} drift={:.2}px",
        (after - before.1).abs()
    );
    assert!((after - before.1).abs() < 1.0);
    assert!(decodes < 40, "decoded off-screen rows: {decodes}");
}
