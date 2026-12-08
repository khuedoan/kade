use std::borrow::Cow;

/// Give generated panes a short label. Convert a zero-based index to a display number.
#[must_use]
pub fn pane_display_name(id: &str, index: Option<usize>) -> Cow<'_, str> {
    if id == "main" {
        return "Main".into();
    }

    let Some((prefix, suffix)) = id.split_once('-') else {
        return id.into();
    };
    let kind = match prefix {
        "shell" => "Shell",
        "job" => "Job",
        _ => return id.into(),
    };
    if suffix.len() != 32 || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return id.into();
    }

    index.map_or(Cow::Borrowed(kind), |index| {
        format!("{kind} {}", index + 1).into()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn pane_labels_preserve_explicit_names_and_replace_generated_ids() {
        assert_eq!(super::pane_display_name("main", None), "Main");
        assert_eq!(
            super::pane_display_name("shell-tools", Some(1)),
            "shell-tools"
        );

        assert_eq!(
            super::pane_display_name("shell-0123456789abcdef0123456789abcdef", Some(1)),
            "Shell 2"
        );
        assert_eq!(
            super::pane_display_name("job-0123456789abcdef0123456789abcdef", None),
            "Job"
        );
    }
}
