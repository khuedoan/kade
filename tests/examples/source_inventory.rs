//! Print an advisory Rust source inventory for an extracted Kade tree.
//!
//! Run with TREE and optional crate paths relative to TREE. Output is sorted TSV
//! with crate, path, production lines and lines before path exclusions.
//! Count all platforms. Exclude test and instrumentation modules and positive
//! cfg conditions that require them. Do not expand macros or evaluate a target.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::Path;
use std::{env, fs, io};

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Lit, Meta, Token};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let tree = args
        .next()
        .ok_or("usage: source_inventory TREE [PATH ...]")?;
    let root = Path::new(&tree);
    let mut paths = BTreeSet::new();
    collect(root, "crates", &mut paths)?;

    if paths.is_empty() {
        return Err("no crate sources in this tree".into());
    }

    let requested: BTreeSet<_> = args.collect();

    if let Some(path) = requested.difference(&paths).next() {
        return Err(format!("unknown crate source: {path}").into());
    }

    let sources = if requested.is_empty() {
        paths
    } else {
        requested
    };

    for path in sources {
        let text = fs::read_to_string(root.join(&path)).map_err(|e| format!("{path}: {e}"))?;
        let lines = count(&text).map_err(|e| format!("{path}:{}: {e}", e.span().start().line))?;
        println!("{}", row(&path, lines));
    }

    Ok(())
}

fn collect(root: &Path, dir: &str, paths: &mut BTreeSet<String>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(dir))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| io::Error::other("invalid UTF-8 path"))?;

        if name.contains(['\t', '\r', '\n']) {
            return Err(io::Error::other("path cannot be written as TSV"));
        }

        let path = format!("{dir}/{name}");
        let parts: Vec<_> = path.split('/').collect();
        let rust = kind.is_file() && Path::new(&name).extension().is_some_and(|ext| ext == "rs");

        match parts.as_slice() {
            ["crates", _] | ["crates", _, "src", ..] if kind.is_dir() => {
                collect(root, &path, paths)?;
            }
            ["crates", _, "build.rs"] | ["crates", _, "src", ..] if rust => {
                paths.insert(path);
            }
            _ => {}
        }
    }

    Ok(())
}

fn row(path: &str, lines: usize) -> String {
    let mut parts = path.split('/');
    let package = parts
        .nth(1)
        .expect("collected paths start with crates/<package>/");
    let support = parts.skip(1).any(|part| {
        matches!(
            part.trim_end_matches(".rs"),
            "tests"
                | "test"
                | "simulation"
                | "scene"
                | "scenes"
                | "fixtures"
                | "frame_recorder"
                | "ui_trace"
                | "bench"
                | "benches"
                | "visual_tests"
                | "test_support"
        )
    });

    let production = if support { 0 } else { lines };
    format!("{package}\t{path}\t{production}\t{lines}")
}

fn count(text: &str) -> syn::Result<usize> {
    let tokens: TokenStream = text.parse()?;
    let file = syn::parse2::<syn::File>(tokens.clone())?;

    // Source spans start at line one. A single excluded item removes its whole line.
    let mut lines = Lines(vec![false; text.split('\n').count() + 1]);
    lines.include(tokens);
    lines.visit_file(&file);

    Ok(text
        .lines()
        .zip(&lines.0[1..])
        .filter(|(line, included)| **included && !line.trim().is_empty())
        .count())
}

struct Lines(Vec<bool>);

impl Lines {
    fn span(&mut self, span: Span) -> &mut [bool] {
        &mut self.0[span.start().line..=span.end().line]
    }

    fn include(&mut self, tokens: TokenStream) {
        for token in tokens {
            if let TokenTree::Group(group) = token {
                self.span(group.span_open()).fill(true);
                self.include(group.stream());
                self.span(group.span_close()).fill(true);
            } else {
                self.span(token.span()).fill(true);
            }
        }
    }
}

fn support_only(condition: &Meta) -> bool {
    match condition {
        Meta::Path(path) => path.is_ident("test"),
        Meta::NameValue(value) => {
            let Expr::Lit(literal) = &value.value else {
                return false;
            };
            let Lit::Str(name) = &literal.lit else {
                return false;
            };

            value.path.is_ident("feature")
                && matches!(
                    name.value().as_str(),
                    "scene" | "visual-tests" | "frame-trace"
                )
        }
        Meta::List(list) => {
            let Ok(items) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                return false;
            };

            if list.path.is_ident("all") {
                items.iter().any(support_only)
            } else {
                list.path.is_ident("any") && items.iter().all(support_only)
            }
        }
    }
}

fn excluded_item(attr: &Attribute) -> bool {
    let path = attr.path();
    path.is_ident("test")
        || (path.segments.len() == 2
            && path.segments[0].ident == "gpui"
            && path.segments[1].ident == "test")
        || (path.is_ident("cfg")
            && attr
                .parse_args::<Meta>()
                .is_ok_and(|condition| support_only(&condition)))
}

macro_rules! visit_item {
    ($method:ident, $item:ident) => {
        fn $method(&mut self, item: &'ast syn::$item) {
            if item.attrs.iter().any(excluded_item) {
                self.span(item.span()).fill(false);
            } else {
                visit::$method(self, item);
            }
        }
    };
}

impl<'ast> Visit<'ast> for Lines {
    visit_item!(visit_item_mod, ItemMod);
    visit_item!(visit_item_fn, ItemFn);
    visit_item!(visit_impl_item_fn, ImplItemFn);
    visit_item!(visit_item_impl, ItemImpl);
    visit_item!(visit_item_struct, ItemStruct);
    visit_item!(visit_item_enum, ItemEnum);
    visit_item!(visit_item_const, ItemConst);
    visit_item!(visit_item_use, ItemUse);
    visit_item!(visit_item_static, ItemStatic);
    visit_item!(visit_item_macro, ItemMacro);
    visit_item!(visit_item_trait, ItemTrait);
    visit_item!(visit_item_type, ItemType);
    visit_item!(visit_field, Field);
    visit_item!(visit_variant, Variant);

    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if attr.path().is_ident("doc") {
            self.span(attr.span()).fill(false);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn support_paths_keep_a_row_but_have_no_production_lines() {
        for (package, suffix, production) in [
            ("server", "src/tests.rs", 0),
            ("desktop", "src/scene/button.rs", 0),
            ("desktop", "src/window/frame_recorder.rs", 0),
            ("desktop", "src/ui_trace.rs", 0),
            ("desktop", "src/ui_trace/metal.rs", 0),
            ("terminal", "src/fixtures/scroll.rs", 0),
            ("server", "build.rs", 3),
            ("desktop", "src/scene_graph.rs", 3),
        ] {
            let path = format!("crates/{package}/{suffix}");
            assert_eq!(
                super::row(&path, 3),
                format!("{package}\t{path}\t{production}\t3")
            );
        }
    }

    #[test]
    fn counts_multiline_tokens_and_delimiters_but_skips_comments() {
        let source = r#"
            //! File
            #[doc = "Description"]
            /// Description
            fn run() {
                // Only a comment.
                let _ = "first

                // inside a literal";
            }
        "#;

        assert_eq!(super::count(source).expect("valid Rust fixture"), 4);
    }

    #[test]
    fn counts_platform_paths_even_when_tests_enable_them() {
        let source = r#"
            #[cfg(any(test, target_os = "macos"))] use std::ffi::OsStr;
            #[cfg(any(unix, feature = "scene"))] fn draw() {}
            #[cfg(not(feature = "visual-tests"))] fn live() {}
            #[cfg(all(target_os = "linux", any(test, feature = "scene")))] fn sample() {}
            #[cfg(any(all(test, unix), feature = "frame-trace"))] mod recorder;
            #[gpui::test(iterations = 3)] fn animation() {}
        "#;
        assert_eq!(super::count(source).expect("valid Rust fixture"), 3);
    }

    #[test]
    fn omits_test_items_and_instrumentation_inside_production_items() {
        let source = r#"
            #[cfg(test)] mod tests { fn check() {} }
            #[gpui::test] fn window() {}
            #[cfg(all(test, unix))] use std::env;
            #[cfg(any(test, feature = "scene"))] type Helper = ();
            #[cfg(target_os = "macos")]
            struct Window {
                #[cfg(feature = "frame-trace")] clock: u64,
                name: String,
            }
            enum Event {
                #[cfg(feature = "visual-tests")] Capture,
                Close,
            }
            impl Window {
                #[test] fn unit() {}
                #[cfg(all(unix, feature = "scene"))] fn scene() {}
                fn close() {}
            }
        "#;

        assert_eq!(super::count(source).expect("valid Rust fixture"), 10);
    }
}
