pub mod draw;

use std::sync::Mutex;
use std::time::Duration;

use tauri::image::Image;
use tauri::{AppHandle, Manager, Runtime};

use crate::preferences::{Lang, active_lang, fill};
use draw::{Glyph, OPEN_FRAME_MS, WORK_FRAME_MS, WORK_FRAMES};

pub const TRAY_ID: &str = "agendar-tray";

#[cfg(any(test, not(target_os = "macos")))]
const IDLE: &[u8] = include_bytes!("../icons/tray-idle-color.png");
#[cfg(any(test, not(target_os = "macos")))]
const NEEDS: &[u8] = include_bytes!("../icons/tray-needs-color.png");
#[cfg(any(test, not(target_os = "macos")))]
const EMPTY: &[u8] = include_bytes!("../icons/tray-empty-color.png");

pub fn first_icon() -> Option<(Image<'static>, bool)> {
    #[cfg(target_os = "macos")]
    {
        let frame = draw::render(Glyph::Idle, true);
        let template = frame.template;
        Some((image(frame), template))
    }
    #[cfg(not(target_os = "macos"))]
    {
        tile(0, 1).map(|image| (image, false))
    }
}

#[cfg(target_os = "macos")]
fn image(frame: draw::Frame) -> Image<'static> {
    Image::new_owned(frame.rgba, frame.width, frame.height)
}

#[cfg(not(target_os = "macos"))]
fn tile(needs: usize, projects: usize) -> Option<Image<'static>> {
    let bytes = if needs > 0 {
        NEEDS
    } else if projects == 0 {
        EMPTY
    } else {
        IDLE
    };
    Image::from_bytes(bytes).ok()
}

pub fn tooltip(needs: usize, working: usize) -> String {
    tooltip_in(needs, working, active_lang())
}

pub fn tooltip_in(needs: usize, working: usize, lang: Lang) -> String {
    let count = needs.to_string();
    let needs = match needs {
        0 => lang
            .pick("nothing needs you", "没有需要你的事", "沒有需要你的事")
            .to_owned(),
        1 => lang
            .pick("1 item needs you", "1 项需要你", "1 項需要你")
            .to_owned(),
        _ => fill(
            lang.pick("{n} items need you", "{n} 项需要你", "{n} 項需要你"),
            &[("n", &count)],
        ),
    };
    let working_count = working.to_string();
    let template = match working {
        0 => "Agendar — {needs}",
        1 => lang.pick(
            "Agendar — 1 agent working, {needs}",
            "Agendar — 1 个 agent 工作中，{needs}",
            "Agendar — 1 個 AI 代理工作中，{needs}",
        ),
        _ => lang.pick(
            "Agendar — {n} agents working, {needs}",
            "Agendar — {n} 个 agent 工作中，{needs}",
            "Agendar — {n} 個 AI 代理工作中，{needs}",
        ),
    };
    fill(template, &[("n", &working_count), ("needs", &needs)])
}

#[cfg(any(test, not(target_os = "macos")))]
fn title(needs: usize) -> Option<String> {
    (needs > 0).then(|| needs.to_string())
}

static COUNTS: Mutex<Option<(usize, usize, usize)>> = Mutex::new(None);

pub fn sync_dock_badge<R: Runtime>(app: &AppHandle<R>) {
    let needs = COUNTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .map_or(0, |(needs, _, _)| needs);
    if let Some(window) = app.get_webview_window("main") {
        let count = (needs > 0).then(|| i64::try_from(needs).unwrap_or(i64::MAX));
        let _ = window.set_badge_count(count);
    }
}

pub fn apply<R: Runtime>(app: &AppHandle<R>, needs: usize, working: usize, projects: usize) {
    *COUNTS.lock().unwrap_or_else(|poison| poison.into_inner()) = Some((needs, working, projects));
    sync_dock_badge(app);
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(image) = tile(needs, projects) {
            let _ = tray.set_icon(Some(image));
        }
        let _ = tray.set_title(title(needs));
    }
    let _ = tray.set_tooltip(Some(tooltip(needs, working)));
}

pub fn glyph(
    (needs, working, projects): (usize, usize, usize),
    motion: bool,
    elapsed_ms: u64,
    since_ms: u64,
) -> Glyph {
    if needs > 0 {
        return Glyph::needs(needs, since_ms, motion);
    }
    if working > 0 && motion {
        let frame = (elapsed_ms / WORK_FRAME_MS) % u64::from(WORK_FRAMES);
        return Glyph::Working(u8::try_from(frame).unwrap_or(0));
    }
    if projects == 0 {
        return Glyph::Empty;
    }
    Glyph::Idle
}

pub fn next_check(glyph: Glyph) -> Duration {
    match glyph {
        Glyph::Working(_) => Duration::from_millis(WORK_FRAME_MS / 2),
        _ if glyph.opening() => Duration::from_millis(OPEN_FRAME_MS / 2),
        _ => Duration::from_millis(500),
    }
}

#[cfg(target_os = "macos")]
pub fn spawn_animator(app: AppHandle, motion: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut shown: Option<(Glyph, bool)> = None;
        let mut arrived = start;
        let mut last_needs = 0;
        let mut dark = true;
        let mut theme_checked: Option<std::time::Instant> = None;
        loop {
            let counts = *COUNTS.lock().unwrap_or_else(|poison| poison.into_inner());
            let needs = counts.map_or(0, |(needs, _, _)| needs);
            if needs > last_needs {
                arrived = std::time::Instant::now();
            }
            last_needs = needs;
            let millis = |at: std::time::Instant| {
                u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)
            };
            let frame = counts.map_or(Glyph::Idle, |counts| {
                glyph(counts, motion(), millis(start), millis(arrived))
            });
            if matches!(frame, Glyph::Needs { .. })
                && theme_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
            {
                theme_checked = Some(std::time::Instant::now());
                dark = app
                    .get_webview_window("main")
                    .and_then(|window| window.theme().ok())
                    .is_none_or(|theme| theme == tauri::Theme::Dark);
            }
            if shown != Some((frame, dark)) {
                shown = Some((frame, dark));
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let Some(tray) = handle.tray_by_id(TRAY_ID) else {
                        return;
                    };
                    let frame = draw::render(frame, dark);
                    let template = frame.template;
                    let _ = tray.set_icon(Some(image(frame)));
                    let _ = tray.set_icon_as_template(template);
                });
            }
            std::thread::sleep(next_check(frame));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::draw::OPEN_FRAMES;
    use super::*;

    #[test]
    fn every_glyph_decodes() {
        assert!(Image::from_bytes(IDLE).is_ok());
        assert!(Image::from_bytes(NEEDS).is_ok());
        assert!(Image::from_bytes(EMPTY).is_ok());
    }

    #[test]
    fn tooltip_counts_items() {
        assert_eq!(tooltip_in(0, 0, Lang::En), "Agendar — nothing needs you");
        assert_eq!(tooltip_in(1, 0, Lang::En), "Agendar — 1 item needs you");
        assert_eq!(tooltip_in(3, 0, Lang::En), "Agendar — 3 items need you");
        assert_eq!(
            tooltip_in(0, 1, Lang::En),
            "Agendar — 1 agent working, nothing needs you"
        );
        assert_eq!(
            tooltip_in(2, 3, Lang::En),
            "Agendar — 3 agents working, 2 items need you"
        );
    }

    #[test]
    fn the_title_counts_what_needs_you() {
        assert_eq!(title(0), None);
        assert_eq!(title(2), Some("2".to_owned()));
    }

    #[test]
    fn the_frame_follows_attention_work_and_motion() {
        let last = OPEN_FRAMES - 1;
        assert_eq!(glyph((0, 0, 1), true, 5_000, 0), Glyph::Idle);
        assert_eq!(glyph((0, 2, 2), true, 0, 0), Glyph::Working(0));
        assert_eq!(
            glyph((0, 2, 2), true, WORK_FRAME_MS * 3, 0),
            Glyph::Working(3)
        );
        assert_eq!(
            glyph((0, 2, 2), true, WORK_FRAME_MS * u64::from(WORK_FRAMES), 0),
            Glyph::Working(0),
            "the fill loops"
        );
        assert_eq!(
            glyph((0, 2, 2), false, 9_999, 0),
            Glyph::Idle,
            "Motion off holds still"
        );
        assert_eq!(
            glyph((3, 5, 2), true, 0, OPEN_FRAME_MS * 2),
            Glyph::Needs { count: 3, open: 2 },
            "needs wins, and counts needs, not agents"
        );
        assert_eq!(
            glyph((3, 5, 2), true, 0, 60_000),
            Glyph::Needs {
                count: 3,
                open: last
            },
            "it opens once, then rests"
        );
        assert_eq!(
            glyph((1, 0, 1), false, 0, 0),
            Glyph::Needs {
                count: 1,
                open: last
            },
            "open at once with Motion off"
        );
        assert_eq!(glyph((0, 0, 0), true, 5_000, 0), Glyph::Empty, "no project");
        assert_eq!(
            glyph((40, 0, 0), true, 0, 60_000),
            Glyph::Needs {
                count: 10,
                open: last
            },
            "an item still needs you; large counts share one glyph"
        );
    }

    #[test]
    fn a_resting_glyph_is_checked_rarely() {
        let resting = Glyph::needs(2, 60_000, true);
        assert!(!resting.opening());
        assert_eq!(next_check(resting), Duration::from_millis(500));
        assert!(next_check(Glyph::needs(2, 0, true)) < Duration::from_millis(OPEN_FRAME_MS));
    }
}
