use std::process::{Command, Stdio};

fn dialog_text<'a>(name: &'a str, reason: &'a str) -> (&'a str, &'a str) {
    (name, reason)
}

pub(super) fn show(name: &str, reason: &str) {
    if ["WAYLAND_DISPLAY", "DISPLAY"]
        .into_iter()
        .all(|key| std::env::var_os(key).is_none_or(|value| value.is_empty()))
    {
        return;
    }

    let (title, body) = dialog_text(name, reason);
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
        if Command::new(helper)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dialog_text;

    #[test]
    fn startup_dialog_preserves_the_failure_reason() {
        assert_eq!(
            dialog_text("Koushi", "could not start Core"),
            ("Koushi", "could not start Core")
        );
        assert_eq!(
            dialog_text("Koushi GPUI", "another Koushi may be running"),
            ("Koushi GPUI", "another Koushi may be running",)
        );
    }
}
