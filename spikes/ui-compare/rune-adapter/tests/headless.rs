use compare_core::conformance::{self, Driver};
use compare_core::engine::{Command, Engine};
use compare_core::timeline::TimelineEvent;
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};
use rune_adapter::{State, view};

fn runtime() -> Runtime<State> {
    let mut rt = Runtime::new(State::new(840.0, 760.0), view, (1280.0, 800.0), Env::new(true, 2.0));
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
    fn settle(&mut self) {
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
    let vp = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("timeline"))?;
    let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("m{id}")))?;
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
    rt.update(|s, _| s.engine.dispatch(Command::Timeline(TimelineEvent::PrependHistory(older))));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let after = row_top(&rt, before.0).expect("anchor row still mounted");
    let drift = (after - before.1).abs();
    eprintln!("RUNE anchor drift after prepend: {drift:.2}px (id {})", before.0);
    assert!(drift < 1.0, "drift {drift}");
}

fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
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
    assert!(rt.state.engine.composer.sent.is_empty(), "Enter during composition sent");
    rt.ime(Ime::Commit("日本".into()));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.engine.composer.sent.is_empty(), "commit alone sent");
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
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.engine.composer.sent.len(), 1, "behaviour changed: re-evaluate finding");
}
