//! Check that unsupported SVG effects and references fall back to plain source text.

use kade_preview::Content;

#[test]
fn svg_effects_and_references_fall_back_to_inert_source() -> anyhow::Result<()> {
    for fragment in [
        r#"<pattern id="tile" width="32" height="32"/><rect width="32" height="32" fill="url(#tile)"/>"#,
        r#"<clipPath id="a"/><clipPath id="b" clip-path="url(#a)"/>"#,
        r#"<rect width="32" height="32" style="filter:blur(1px)"/>"#,
        r#"<image width="32" height="32" href="file:///tmp/photo.png"/>"#,
        r##"<g id="a"><use href="#a"/></g>"##,
        r"<script>alert(1)</script>",
        r#"<g opacity="0.5"><rect width="8000" height="4000"/></g>"#,
    ] {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">{fragment}</svg>"#
        );
        let preview = kade_preview::decode("logo.svg", source.as_bytes(), &[])?;
        assert!(
            matches!(preview.content, Content::Text(ref literal) if literal == &source),
            "{fragment}"
        );
        assert_eq!(preview.suffix, ".txt");
    }

    Ok(())
}
