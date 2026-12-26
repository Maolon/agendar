#![deny(unsafe_op_in_unsafe_fn)]

use serde::{Deserialize, Serialize};

pub const MAX_REGIONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    Glass,
    Solid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Fill,
    TopLeft,
    TopCenter,
    TopRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub anchor: Anchor,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tint {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Tint {
    fn sane(&self) -> bool {
        [self.r, self.g, self.b, self.a]
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
    }
}

impl Region {
    fn sane(&self) -> bool {
        [self.x, self.y, self.width, self.height, self.radius]
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0 && *value <= 100_000.0)
            && self.width > 0.0
            && self.height > 0.0
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn native_frame(
    region: &Region,
    origin: (f64, f64),
    parent_height: f64,
    flipped: bool,
) -> (f64, f64, f64, f64) {
    let x = origin.0 + region.x;
    let y = if flipped {
        origin.1 + region.y
    } else {
        parent_height - origin.1 - region.y - region.height
    };
    (x, y, region.width, region.height)
}

pub fn sanitize(regions: Vec<Region>) -> Vec<Region> {
    regions
        .into_iter()
        .filter(Region::sane)
        .take(MAX_REGIONS)
        .collect()
}

pub fn material() -> Material {
    #[cfg(target_os = "macos")]
    {
        macos::material()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Material::Solid
    }
}

pub fn set_regions<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    regions: Vec<Region>,
    tint: Option<Tint>,
) -> tauri::Result<()> {
    let regions = sanitize(regions);
    let tint = tint.filter(Tint::sane);
    #[cfg(target_os = "macos")]
    {
        macos::set_regions(window, regions, tint)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, regions, tint);
        Ok(())
    }
}

pub fn prefer_display_rate<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::prefer_display_rate(window)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSView, NSWindowOrderingMode,
        NSWorkspace,
    };
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};

    const NEAR_60_FPS: &str = "PreferPageRenderingUpdatesNear60FPSEnabled";

    pub fn prefer_display_rate<R: tauri::Runtime>(
        window: &tauri::WebviewWindow<R>,
    ) -> tauri::Result<()> {
        window.with_webview(|platform| {
            if MainThreadMarker::new().is_none() {
                return;
            }
            let pointer = platform.inner().cast::<AnyObject>();
            if pointer.is_null() {
                return;
            }
            let Some(class) = AnyClass::get(c"WKPreferences") else {
                return;
            };
            if !class.metaclass().responds_to(sel!(_features)) {
                return;
            }
            unsafe {
                let webview: &AnyObject = &*pointer;
                let configuration: Option<Retained<AnyObject>> = msg_send![webview, configuration];
                let Some(configuration) = configuration else {
                    return;
                };
                let preferences: Option<Retained<AnyObject>> =
                    msg_send![&*configuration, preferences];
                let Some(preferences) = preferences else {
                    return;
                };
                if !preferences
                    .class()
                    .responds_to(sel!(_setEnabled:forFeature:))
                {
                    return;
                }
                let features: Option<Retained<NSArray<AnyObject>>> = msg_send![class, _features];
                let Some(features) = features else {
                    return;
                };
                for feature in features.iter() {
                    if !feature.class().responds_to(sel!(key)) {
                        continue;
                    }
                    let key: Option<Retained<NSString>> = msg_send![&*feature, key];
                    if key.is_some_and(|key| key.to_string() == NEAR_60_FPS) {
                        let _: () = msg_send![
                            &*preferences,
                            _setEnabled: Bool::NO,
                            forFeature: &*feature
                        ];
                    }
                }
            }
        })
    }

    use super::{Anchor, Material, Region, Tint, native_frame};

    thread_local! {
        static VIEWS: RefCell<HashMap<String, Vec<Retained<NSGlassEffectView>>>> =
            RefCell::new(HashMap::new());
    }

    pub fn material() -> Material {
        if AnyClass::get(c"NSGlassEffectView").is_none() {
            return Material::Solid;
        }
        if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency() {
            return Material::Solid;
        }
        Material::Glass
    }

    pub fn set_regions<R: tauri::Runtime>(
        window: &tauri::WebviewWindow<R>,
        regions: Vec<Region>,
        tint: Option<Tint>,
    ) -> tauri::Result<()> {
        let regions = if material() == Material::Glass {
            regions
        } else {
            Vec::new()
        };
        let label = window.label().to_owned();
        window.with_webview(move |platform| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let pointer = platform.inner().cast::<NSView>();
            if pointer.is_null() {
                return;
            }
            let (webview, parent) = unsafe {
                let webview: &NSView = &*pointer;
                (webview, webview.superview())
            };
            let Some(parent) = parent else {
                return;
            };
            apply(mtm, &label, &parent, webview, &regions, tint);
        })
    }

    fn apply(
        mtm: MainThreadMarker,
        label: &str,
        parent: &NSView,
        webview: &NSView,
        regions: &[Region],
        tint: Option<Tint>,
    ) {
        let tint = tint
            .map(|tint| NSColor::colorWithSRGBRed_green_blue_alpha(tint.r, tint.g, tint.b, tint.a));
        VIEWS.with(|windows| {
            let mut windows = windows.borrow_mut();
            let views = windows.entry(label.to_owned()).or_default();
            while views.len() > regions.len() {
                if let Some(view) = views.pop() {
                    view.removeFromSuperview();
                }
            }
            while views.len() < regions.len() {
                let view = NSGlassEffectView::new(mtm);
                parent.addSubview_positioned_relativeTo(
                    &view,
                    NSWindowOrderingMode::Below,
                    Some(webview),
                );
                views.push(view);
            }
            let origin = webview.frame().origin;
            let parent_height = parent.bounds().size.height;
            let flipped = parent.isFlipped();
            for (view, region) in views.iter().zip(regions) {
                let (x, y, width, height) =
                    native_frame(region, (origin.x, origin.y), parent_height, flipped);
                view.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)));
                view.setCornerRadius(region.radius);
                view.setTintColor(tint.as_deref());
                view.setAutoresizingMask(mask(region.anchor, flipped));
            }
        });
    }

    fn mask(anchor: Anchor, flipped: bool) -> NSAutoresizingMaskOptions {
        let top = if flipped {
            NSAutoresizingMaskOptions::ViewMaxYMargin
        } else {
            NSAutoresizingMaskOptions::ViewMinYMargin
        };
        match anchor {
            Anchor::Fill => {
                NSAutoresizingMaskOptions::ViewHeightSizable
                    | NSAutoresizingMaskOptions::ViewMaxXMargin
            }
            Anchor::TopLeft => top | NSAutoresizingMaskOptions::ViewMaxXMargin,
            Anchor::TopCenter => {
                top | NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin
            }
            Anchor::TopRight => top | NSAutoresizingMaskOptions::ViewMinXMargin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(width: f64) -> Region {
        Region {
            x: 8.0,
            y: 8.0,
            width,
            height: 100.0,
            radius: 14.0,
            anchor: Anchor::Fill,
        }
    }

    #[test]
    fn malformed_regions_are_dropped_and_the_count_is_capped() {
        let mut regions = vec![region(0.0), region(f64::NAN), region(-1.0)];
        regions.extend(std::iter::repeat_n(region(240.0), 12));
        let kept = sanitize(regions);
        assert_eq!(kept.len(), MAX_REGIONS);
        assert!(kept.iter().all(|region| region.width == 240.0));
    }

    #[test]
    fn the_inset_popover_panel_keeps_its_gutter_in_native_coordinates() {
        let panel = Region {
            x: 12.0,
            y: 8.0,
            width: 380.0,
            height: 420.0,
            radius: 16.0,
            anchor: Anchor::Fill,
        };
        assert_eq!(
            native_frame(&panel, (0.0, 0.0), 444.0, false),
            (12.0, 16.0, 380.0, 420.0)
        );
        assert_eq!(
            native_frame(&panel, (0.0, 0.0), 444.0, true),
            (12.0, 8.0, 380.0, 420.0)
        );
        let (x, y, width, height) = native_frame(&panel, (0.0, 0.0), 444.0, false);
        assert_eq!(404.0 - x - width, 12.0);
        assert_eq!(444.0 - y - height, 8.0);
    }

    #[test]
    fn regions_decode_from_the_page_shape() {
        let region: Region = serde_json::from_str(
            r#"{"x":8,"y":8,"width":240,"height":600,"radius":14,"anchor":"fill"}"#,
        )
        .expect("decodes");
        assert_eq!(region.anchor, Anchor::Fill);
        assert!(serde_json::from_str::<Region>(r#"{"x":8}"#).is_err());
    }
}
