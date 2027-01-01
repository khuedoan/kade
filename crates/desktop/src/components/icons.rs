use std::borrow::Cow;

/// GPUI asset source for the SVG icons bundled with the application.
pub struct Icons;

macro_rules! icons {
    ($($name:literal $(as $alias:literal)?),+ $(,)?) => {
        impl gpui::AssetSource for Icons {
            fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
                let bytes: &[u8] = match path {
                    $($name $(| $alias)? => include_bytes!(concat!("../../assets/icons/", $name, ".svg")),)+
                    _ => return Ok(None),
                };

                Ok(Some(Cow::Borrowed(bytes)))
            }

            fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
                Ok([$($name, $($alias,)?)+].into_iter().filter(|name| name.starts_with(path))
                    .map(Into::into).collect())
            }
        }
    };
}

icons!(
    "arrow-right",
    "bell",
    "boxes-linked",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "clock",
    "code",
    "columns-2",
    "command",
    "copy",
    "database",
    "dot",
    "download",
    "ellipsis",
    "external-link",
    "eye",
    "file-text" as "document",
    "folder",
    "git-branch" as "branch",
    "globe",
    "grip-vertical",
    "keyboard",
    "laptop",
    "layers",
    "layers-plus",
    "layout-grid",
    "link",
    "list-filter",
    "loader-circle",
    "maximize-2",
    "minimize-2",
    "minus",
    "package",
    "panel-left",
    "panel-right",
    "panels-top-left",
    "picture-in-picture-2",
    "plus",
    "qr-code",
    "rows-2",
    "scan-qr-code",
    "search",
    "server",
    "settings" as "gear",
    "star",
    "tag",
    "terminal",
    "user" as "person",
    "x",
);

#[cfg(test)]
mod tests {
    use super::Icons;
    use gpui::AssetSource as _;
    use kade_protocol::api::client::prompt::PICKER_ICONS;
    use std::str;

    #[test]
    fn every_picker_name_loads_a_bundled_icon() {
        for &name in PICKER_ICONS {
            assert!(
                Icons.load(name).expect("Load picker icon").is_some(),
                "{name}"
            );
        }
    }

    #[test]
    fn bundled_icons_use_lucide_names_and_a_common_view_box() {
        for name in Icons.list("").unwrap() {
            let bytes = Icons.load(&name).unwrap().unwrap();
            let svg = str::from_utf8(&bytes).unwrap();
            assert!(svg.starts_with("<!-- @license lucide-static "), "{name}");
            assert!(svg.contains(r#"viewBox="0 0 24 24""#), "{name}");

            let canonical = svg
                .split_once("class=\"lucide lucide-")
                .unwrap()
                .1
                .split_once('"')
                .unwrap()
                .0;
            assert_eq!(Icons.load(canonical).unwrap().as_deref(), Some(&*bytes));
        }
    }
}
