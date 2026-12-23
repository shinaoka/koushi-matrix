use std::ffi::OsString;
use std::process::{Command, Stdio};

pub(super) fn show(name: &str, reason: &str) {
    show_with(
        name,
        reason,
        |key| std::env::var_os(key),
        |helper, args| {
            Command::new(helper)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
        },
    );
}

fn show_with(
    title: &str,
    body: &str,
    mut env: impl FnMut(&str) -> Option<OsString>,
    mut spawn: impl FnMut(&str, &[&str]) -> bool,
) {
    if ["WAYLAND_DISPLAY", "DISPLAY"]
        .into_iter()
        .all(|key| env(key).is_none_or(|value| value.is_empty()))
    {
        return;
    }

    let helpers: [(&str, &[&str]); 3] = [
        (
            "zenity",
            &["--error", "--no-markup", "--title", title, "--text", body],
        ),
        ("kdialog", &["--title", title, "--error", body]),
        ("xmessage", &["-title", title, "-center", body]),
    ];
    // Do not wait for dismissal: exiting releases the startup data lock.
    for (helper, args) in helpers {
        if spawn(helper, args) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::show_with;

    #[test]
    fn all_helpers_receive_the_reason_when_spawns_fail() {
        const TITLE: &str = "Koushi GPUI";
        const REASON: &str = "could not open <data dir>";
        let expected: [(&str, &[&str]); 3] = [
            (
                "zenity",
                &["--error", "--no-markup", "--title", TITLE, "--text", REASON],
            ),
            ("kdialog", &["--title", TITLE, "--error", REASON]),
            ("xmessage", &["-title", TITLE, "-center", REASON]),
        ];
        let mut expected = expected.into_iter();
        show_with(
            TITLE,
            REASON,
            |key| (key == "DISPLAY").then(|| ":99".into()),
            |helper, args| {
                assert_eq!(Some((helper, args)), expected.next());
                false
            },
        );
        assert_eq!(expected.next(), None);
    }

    #[test]
    fn stops_after_the_first_successful_spawn() {
        let mut calls = Vec::new();
        show_with(
            "Koushi",
            "another Koushi may be running",
            |key| (key == "WAYLAND_DISPLAY").then(|| "wayland-test".into()),
            |helper, _| {
                calls.push(helper.to_owned());
                helper == "kdialog"
            },
        );
        assert_eq!(calls, ["zenity", "kdialog"]);
    }

    #[test]
    fn skips_helpers_when_displays_are_empty_or_unset() {
        for display in [None, Some("".into())] {
            show_with(
                "Koushi",
                "could not start Core",
                |_| display.clone(),
                |helper, _| panic!("unexpected spawn: {helper}"),
            );
        }
    }
}
