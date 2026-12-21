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
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "columns-2",
    "ellipsis",
    "grip-vertical",
    "layers",
    "layers-plus",
    "layout-grid",
    "list-filter",
    "loader-circle",
    "maximize-2",
    "minimize-2",
    "minus",
    "panel-left",
    "panel-right",
    "panels-top-left",
    "picture-in-picture-2",
    "plus",
    "rows-2",
    "search",
    "settings" as "gear",
    "star",
    "x",
);
