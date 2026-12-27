#[cfg(target_os = "linux")]
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "windows")]
pub(super) fn show(name: &str, reason: &str) {
    const MB_OK: u32 = 0;
    const MB_ICONERROR: u32 = 0x10;
    // This process has no other window to bring it to the front.
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    let title = wide(name);
    let body = wide(reason);
    // SAFETY: both buffers are NUL-terminated UTF-16 and outlive the call.
    unsafe {
        message_box_w(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "MessageBoxW"]
    fn message_box_w(
        window: *mut std::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        kind: u32,
    ) -> i32;
}

#[cfg(any(target_os = "windows", test))]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(all(test, target_os = "linux"))]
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

#[cfg(test)]
mod wide_tests {
    use super::wide;

    #[test]
    fn windows_dialog_text_is_nul_terminated_utf16() {
        let encoded = wide("Koushi 光");
        assert_eq!(encoded.last(), Some(&0));
        assert_eq!(
            &encoded[..encoded.len() - 1],
            "Koushi 光".encode_utf16().collect::<Vec<_>>().as_slice()
        );
        assert_eq!(encoded.iter().filter(|&&unit| unit == 0).count(), 1);
    }
}
