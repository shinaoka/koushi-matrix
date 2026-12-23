//! An assistant asks for access: who is asked what, and what an answer does.

extern crate gpui_kit as gpui;

use std::time::{Duration, Instant};

use futures::channel::oneshot::Receiver;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext,
    component::{Root, WindowExt as _},
};
use koushi_gpui_bridge::{
    accounts::{Accounts, Credentials},
    assistants::{Assistants, Need},
};
use koushi_gpui_client::{accounts::AccountTabs, assistants::AssistantCenter, shell::Shell};

const ACCOUNT: &str = "account:@one:example.invalid";

struct Case {
    center: Entity<AssistantCenter>,
}

impl Case {
    fn new<'a>(name: &str, cx: &'a mut TestAppContext) -> (Self, &'a mut VisualTestContext) {
        cx.update(gpui_kit::init);
        // Core wakes tasks from threads of its own.
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-ask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let (assistants, states) = Assistants::start(&accounts, dir);
        accounts.restore();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        wait(cx, |cx| {
            tabs.read_with(cx, |tabs, _| tabs.to_show().is_some())
        });
        let center = cx.update(|cx| AssistantCenter::start(assistants, states, tabs.clone(), cx));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(tabs, None, window, cx));
            Root::new(view, window, cx)
        });
        (Self { center }, cx)
    }

    fn ask(&self, client: &str, need: Need, cx: &mut VisualTestContext) -> Receiver<bool> {
        self.center.read_with(cx, |center, _| {
            center.assistants().ask(client, ACCOUNT, need)
        })
    }

    /// Waits until this many requests are open, and tells their numbers.
    fn pending(&self, count: usize, cx: &mut VisualTestContext) -> Vec<u64> {
        let numbers = |cx: &TestAppContext| -> Vec<u64> {
            self.center.read_with(cx, |center, _| {
                let pending = &center.state().pending;
                pending.iter().map(|asked| asked.request_id).collect()
            })
        };
        wait(cx, |cx| numbers(cx).len() == count);
        draw(cx);
        numbers(cx)
    }
}

/// Core runs on threads of its own.
fn wait(cx: &mut TestAppContext, done: impl Fn(&mut TestAppContext) -> bool) {
    let start = Instant::now();
    while !done(cx) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "nothing happened"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

/// A dialog's way out is animated.
fn gone(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(1));
    draw(cx);
    draw(cx);
}

fn shows(id: String, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| {
        let id = gpui_kit::SharedString::from(id);
        window.try_find(id).is_some()
    })
}

fn click(id: String, cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.click(gpui_kit::SharedString::from(id), cx));
    cx.run_until_parked();
}

fn answered(mut answer: Receiver<bool>, cx: &mut VisualTestContext) -> bool {
    let start = Instant::now();
    loop {
        if let Some(answer) = answer.try_recv().unwrap() {
            return answer;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no answer");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_request_cannot_be_allowed_the_moment_it_appears(cx: &mut TestAppContext) {
    let (case, cx) = Case::new("arming", cx);
    let mut read = case.ask("synthetic", Need::Read, cx);
    let id = case.pending(1, cx)[0];
    let allow = format!("assistant-allow-{id}");
    assert!(shows(allow.clone(), cx));

    click(allow.clone(), cx);
    assert_eq!(read.try_recv(), Ok(None), "a stray click allows nothing");

    cx.executor().advance_clock(Duration::from_millis(1100));
    draw(cx);
    click(allow.clone(), cx);
    assert!(answered(read, cx));
    case.pending(0, cx);
    gone(cx);
    assert!(!shows(allow, cx), "the dialog is gone");

    // Only what was allowed: another permission is another question.
    let again = case.ask("synthetic", Need::Read, cx);
    assert!(answered(again, cx));
    let send = case.ask("synthetic", Need::Send, cx);
    let id = case.pending(1, cx)[0];
    click(format!("assistant-deny-{id}"), cx);
    assert!(!answered(send, cx));
}

#[gpui::test]
fn requests_are_asked_one_after_another_and_closing_answers_none(cx: &mut TestAppContext) {
    let (case, cx) = Case::new("order", cx);
    let mut first = case.ask("one", Need::Read, cx);
    let one = case.pending(1, cx)[0];
    let _second = case.ask("two", Need::Read, cx);
    let two = case.pending(2, cx)[1];
    let deny = |id| format!("assistant-deny-{id}");
    assert!(shows(deny(one), cx) && !shows(deny(two), cx));

    cx.simulate_keystrokes("escape");
    gone(cx);
    assert_eq!(first.try_recv(), Ok(None), "it still waits");
    assert!(!shows(deny(one), cx), "asked once");
    assert!(shows(deny(two), cx));
    assert_eq!(case.pending(2, cx), [one, two], "both stay in the settings");
}

#[gpui::test]
fn a_question_closed_with_other_dialogs_is_asked_again(cx: &mut TestAppContext) {
    let (case, cx) = Case::new("again", cx);
    let mut read = case.ask("synthetic", Need::Read, cx);
    let id = case.pending(1, cx)[0];
    let deny = format!("assistant-deny-{id}");
    for close_all in [true, false] {
        assert!(shows(deny.clone(), cx));
        cx.update(|window, cx| {
            if close_all {
                window.close_all_dialogs(cx);
            } else {
                koushi_gpui_client::ui::close_dialog(window, cx);
            }
        });
        gone(cx);
        assert_eq!(read.try_recv(), Ok(None), "closing answers nothing");
    }
    click(deny, cx);
    assert!(!answered(read, cx));
}
