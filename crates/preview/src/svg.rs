use image::RgbaImage;
use resvg::{tiny_skia, usvg};
use usvg::fontdb::Database;
use usvg::roxmltree::Node;

pub(super) fn render(text: &str, font: &[u8]) -> Option<RgbaImage> {
    let xml = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    if xml.root_element().tag_name().name() != "svg"
        || xml.descendants().filter(Node::is_element).any(|node| {
            node.ancestors().take(33).count() > 32
                || matches!(
                    node.tag_name().name(),
                    "filter"
                        | "image"
                        | "script"
                        | "foreignObject"
                        | "pattern"
                        | "clipPath"
                        | "use"
                        | "mask"
                        | "marker"
                )
        })
    {
        return None;
    }

    let mut options = usvg::Options::default();
    let mut fonts = Database::new();
    if !font.is_empty() {
        fonts.load_font_data(font.to_owned());
        let family = fonts
            .faces()
            .next()
            .and_then(|face| face.families.first())
            .map(|(family, _)| family.clone());
        if let Some(family) = family {
            fonts.set_sans_serif_family(&family);
            fonts.set_serif_family(&family);
            fonts.set_monospace_family(&family);
            options.font_family = family;
        }
    }

    let resolvers = usvg::Resolvers {
        font: &usvg::FontdbResolver::new(move || fonts),
        image_href: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            resolve_data: Box::new(|_, _, _, _| None),
        },
    };
    let tree = usvg::Tree::from_xmltree(&xml, &options, &resolvers).ok()?;
    if !tree.filters().is_empty() || !tree.clip_paths().is_empty() {
        return None;
    }

    let size = tree.size();
    let scale = (1600.0 / size.width().max(size.height())).min(4.);
    if !layers_fit(tree.root(), scale, 0) {
        return None;
    }
    let scaled = size.scale_by(scale)?.to_int_size();
    let (width, height) = (scaled.width(), scaled.height());

    let mut pixels = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );

    let mut rgba = RgbaImage::new(width, height);
    for (target, src) in rgba.pixels_mut().zip(pixels.pixels()) {
        let color = src.demultiply();
        target.0 = [color.red(), color.green(), color.blue(), color.alpha()];
    }

    Some(rgba)
}

fn layers_fit(group: &usvg::Group, scale: f32, mut depth: usize) -> bool {
    if group.should_isolate() {
        depth += 1;
        let Some(bounds) = group.abs_layer_bounding_box() else {
            return false;
        };
        let extent = bounds.width().max(bounds.height()) * scale;
        if depth > 4 || !(0.0..=2048.0).contains(&extent) {
            return false;
        }
    }
    group.children().iter().all(|node| match node {
        usvg::Node::Group(child) => layers_fit(child, scale, depth),
        usvg::Node::Text(text) => layers_fit(text.flattened(), scale, depth),
        _ => true,
    })
}
