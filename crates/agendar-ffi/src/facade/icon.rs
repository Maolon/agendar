#![forbid(unsafe_code)]

use agendar_core::{AgendarError, ErrorCode};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Tree};

use super::FfiError;

pub const SVG_ICON_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const SVG_ICON_MIN_PX: u32 = 16;
pub const SVG_ICON_MAX_PX: u32 = 512;

fn svg_refused(message: impl Into<String>) -> FfiError {
    AgendarError::validation(message).with_field("/svg").into()
}

pub fn render_svg_icon_png(svg: Vec<u8>, size_px: u32) -> Result<Vec<u8>, FfiError> {
    if svg.is_empty() {
        return Err(svg_refused("The SVG icon is empty."));
    }
    if svg.len() > SVG_ICON_MAX_BYTES {
        return Err(svg_refused(format!(
            "The SVG icon must be at most {SVG_ICON_MAX_BYTES} bytes; got {}.",
            svg.len()
        )));
    }
    let px = size_px.clamp(SVG_ICON_MIN_PX, SVG_ICON_MAX_PX);
    let options = Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    };
    let tree = Tree::from_data(&svg, &options)
        .map_err(|error| svg_refused(format!("The SVG icon cannot be parsed: {error}.")))?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err(svg_refused("The SVG icon has no drawable size."));
    }
    let mut pixmap =
        Pixmap::new(px, px).ok_or_else(|| svg_refused("Cannot allocate the icon image."))?;
    let edge = px as f32;
    let scale = (edge / width).min(edge / height);
    if !(scale.is_finite() && scale > 0.0) {
        return Err(svg_refused("The SVG icon has no drawable size."));
    }
    let tx = (edge - width * scale) / 2.0;
    let ty = (edge - height * scale) / 2.0;
    let transform = Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot encode the icon image: {error}."),
        )
        .into()
    })
}
