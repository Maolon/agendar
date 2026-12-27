#![forbid(unsafe_code)]

use std::path::Path;

use agendar_ffi::{FfiError, SVG_ICON_MAX_BYTES, render_svg_icon_png};

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn png_size(png: &[u8]) -> (u32, u32) {
    assert!(png.starts_with(PNG_MAGIC), "not a PNG");
    assert_eq!(&png[12..16], b"IHDR");
    let word = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().expect("word"));
    (word(16), word(20))
}

fn alphas(png: &[u8]) -> (u32, Vec<u8>) {
    let pixmap = resvg::tiny_skia::Pixmap::decode_png(png).expect("decode");
    let alphas = pixmap.pixels().iter().map(|pixel| pixel.alpha()).collect();
    (pixmap.width(), alphas)
}

fn validation(error: FfiError) -> String {
    match error {
        FfiError::Core { code, .. } => code,
        other => panic!("not a core error: {other:?}"),
    }
}

#[test]
fn the_app_icon_renders_to_an_exact_square_png() {
    let svg = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../app/src-tauri/icons/source/agendar-icon.svg"),
    )
    .expect("app icon");
    for size in [64, 180, 512] {
        let png = render_svg_icon_png(svg.clone(), size).expect("render");
        assert_eq!(png_size(&png), (size, size));
        let (_, alpha) = alphas(&png);
        assert!(alpha.iter().any(|&a| a > 0), "something is drawn at {size}");
    }
}

#[test]
fn the_size_is_clamped() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#f80"/></svg>"##;
    assert_eq!(
        png_size(&render_svg_icon_png(svg.to_vec(), 0).expect("tiny")),
        (16, 16)
    );
    assert_eq!(
        png_size(&render_svg_icon_png(svg.to_vec(), 4096).expect("huge")),
        (512, 512)
    );
    let (_, alpha) = alphas(&render_svg_icon_png(svg.to_vec(), 32).expect("square"));
    assert!(alpha.iter().all(|&a| a == 255));
}

#[test]
fn a_wide_icon_is_contained_and_centred() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 10"><rect width="40" height="10" fill="#08f"/></svg>"##;
    let png = render_svg_icon_png(svg.to_vec(), 64).expect("wide");
    assert_eq!(png_size(&png), (64, 64));
    let (width, alpha) = alphas(&png);
    let at = |x: u32, y: u32| alpha[(y * width + x) as usize];
    assert_eq!(at(32, 0), 0, "top edge is clear");
    assert_eq!(at(32, 63), 0, "bottom edge is clear");
    assert_eq!(at(32, 32), 255, "the middle is drawn");
    assert_eq!(at(0, 32), 255, "the band spans the full width");
    assert_eq!(at(63, 32), 255, "the band spans the full width");
    let tall = br##"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="300"><rect width="3" height="300"/></svg>"##;
    assert_eq!(
        png_size(&render_svg_icon_png(tall.to_vec(), 48).expect("tall")),
        (48, 48)
    );
}

#[test]
fn bad_input_is_a_validation_error() {
    assert_eq!(
        validation(render_svg_icon_png(Vec::new(), 64).expect_err("empty")),
        "E_VALIDATION"
    );
    assert_eq!(
        validation(render_svg_icon_png(b"not an svg".to_vec(), 64).expect_err("garbage")),
        "E_VALIDATION"
    );
    assert_eq!(
        validation(render_svg_icon_png(b"<svg".to_vec(), 64).expect_err("truncated")),
        "E_VALIDATION"
    );
    let mut big = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><!--"#.to_vec();
    big.resize(SVG_ICON_MAX_BYTES + 1, b' ');
    big.extend_from_slice(b"--></svg>");
    assert_eq!(
        validation(render_svg_icon_png(big, 64).expect_err("oversized")),
        "E_VALIDATION"
    );
}

#[test]
fn an_image_href_never_reads_a_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let inner = dir.path().join("inner.svg");
    std::fs::write(
        &inner,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#f00"/></svg>"##,
    )
    .expect("inner");
    let outer = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 8 8"><image width="8" height="8" xlink:href="{}"/></svg>"#,
        inner.display()
    );
    let png = render_svg_icon_png(outer.into_bytes(), 32).expect("render");
    let (_, alpha) = alphas(&png);
    assert!(alpha.iter().all(|&a| a == 0), "the file was not drawn");
}
