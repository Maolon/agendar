pub const WORK_FRAMES: u8 = 24;
pub const WORK_FRAME_MS: u64 = 300;
pub const OPEN_FRAMES: u8 = 10;
pub const OPEN_FRAME_MS: u64 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Idle,
    Empty,
    Working(u8),
    Needs { count: u8, open: u8 },
}

impl Glyph {
    pub fn needs(needs: usize, since_ms: u64, motion: bool) -> Self {
        let last = OPEN_FRAMES - 1;
        let open = if motion {
            u8::try_from(since_ms / OPEN_FRAME_MS).map_or(last, |frame| frame.min(last))
        } else {
            last
        };
        let count = u8::try_from(needs.min(10)).unwrap_or(10);
        Self::Needs { count, open }
    }

    pub fn opening(self) -> bool {
        matches!(self, Self::Needs { open, .. } if open + 1 < OPEN_FRAMES)
    }
}

pub struct Frame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub template: bool,
}

const HEIGHT: u32 = 36;
const MARGIN: f32 = 1.0;
const STEP_W: f32 = 9.0;
const STEP_H: f32 = 18.0;
const GAP: f32 = 3.0;
const CORNER: f32 = 2.75;
const OPEN_CORNER: f32 = 4.5;
const OPEN_W: f32 = 19.0;
const OPEN_WIDE_W: f32 = 27.0;
const CURRENT: usize = 2;

const TRACK: f32 = 0.28;
const RECEDED: f32 = 0.6;
const AMBER: [u8; 3] = [0xF2, 0xA0, 0x2C];
const NUMBER: [u8; 3] = [0x30, 0x1C, 0x00];

pub fn render(glyph: Glyph, dark: bool) -> Frame {
    let (count, open) = match glyph {
        Glyph::Needs { count, open } => {
            let t = f32::from(open) / f32::from(OPEN_FRAMES - 1);
            (count, 1.0 - (1.0 - t.min(1.0)).powi(3))
        }
        _ => (0, 0.0),
    };
    let needs = count > 0;
    let full = match count {
        0 => STEP_W,
        1..=9 => OPEN_W,
        _ => OPEN_WIDE_W,
    };
    let current_w = STEP_W + (full - STEP_W) * open;
    let width = MARGIN * 2.0 + STEP_W * 3.0 + GAP * 3.0 + full;
    let first_left = MARGIN + full - current_w;
    let top = (HEIGHT as f32 - STEP_H) / 2.0;
    let fill = match glyph {
        Glyph::Working(frame) => {
            let rising = f32::from(WORK_FRAMES) * 2.0 / 3.0;
            (f32::from(frame) / (rising - 1.0)).min(1.0)
        }
        _ => 0.0,
    };
    let done = match glyph {
        Glyph::Empty => TRACK,
        _ => 1.0 - (1.0 - RECEDED) * open,
    };
    let ink: [u8; 3] = if needs && dark { [255; 3] } else { [0; 3] };
    let number_alpha = ((open - 0.7) / 0.3).clamp(0.0, 1.0);

    let width_px = width as u32;
    let mut rgba = Vec::with_capacity((width_px * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..width_px {
            let at = (x as f32 + 0.5, y as f32 + 0.5);
            let mut color = ink;
            let mut alpha: f32 = 0.0;
            let mut left = first_left;
            for step in 0..4 {
                let amber = needs && step == CURRENT;
                let w = if step == CURRENT { current_w } else { STEP_W };
                let corner = if amber {
                    CORNER + (OPEN_CORNER - CORNER) * open
                } else {
                    CORNER
                };
                let centre = (left + w / 2.0, top + STEP_H / 2.0);
                let cover = coverage(rounded_box(at, centre, (w / 2.0, STEP_H / 2.0), corner));
                if cover > 0.0 {
                    if amber {
                        let number = coverage(number_distance(count, at, centre)) * number_alpha;
                        color = mix(AMBER, NUMBER, number);
                        alpha = cover;
                    } else {
                        let level = top + STEP_H * (1.0 - fill);
                        let opacity = match step {
                            0 | 1 => done,
                            CURRENT => TRACK + (1.0 - TRACK) * coverage(level - at.1),
                            _ => TRACK,
                        };
                        alpha = cover * opacity;
                    }
                }
                left += w + GAP;
            }
            rgba.extend_from_slice(&color);
            rgba.push((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    Frame {
        rgba,
        width: width_px,
        height: HEIGHT,
        template: !needs,
    }
}

fn coverage(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

fn mix(from: [u8; 3], to: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| {
        let (a, b) = (f32::from(from[i]), f32::from(to[i]));
        (a + (b - a) * t).round() as u8
    })
}

fn rounded_box(at: (f32, f32), (cx, cy): (f32, f32), (hw, hh): (f32, f32), corner: f32) -> f32 {
    let qx = (at.0 - cx).abs() - (hw - corner);
    let qy = (at.1 - cy).abs() - (hh - corner);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - corner
}

const DIGIT_W: f32 = 5.0;
const DIGIT_H: f32 = 9.0;
const STROKE: f32 = 2.1;

enum Stroke {
    Line((f32, f32), (f32, f32)),
    Arc((f32, f32), f32, f32, f32),
}
use Stroke::{Arc, Line};

const fn digit(value: u8) -> &'static [Stroke] {
    match value {
        1 => &[Line((3.1, 0.0), (3.1, 9.0)), Line((3.1, 0.0), (0.9, 1.7))],
        2 => &[
            Arc((2.45, 2.45), 2.45, 190.0, 205.0),
            Line((4.46, 3.86), (0.2, 9.0)),
            Line((0.2, 9.0), (5.0, 9.0)),
        ],
        3 => &[
            Arc((2.4, 2.2), 2.2, 205.0, 245.0),
            Arc((2.4, 6.7), 2.3, 270.0, 250.0),
        ],
        4 => &[
            Line((3.6, 0.0), (0.0, 6.4)),
            Line((0.0, 6.4), (5.3, 6.4)),
            Line((3.6, 0.0), (3.6, 9.0)),
        ],
        5 => &[
            Line((4.5, 0.0), (0.8, 0.0)),
            Line((0.8, 0.0), (0.45, 4.3)),
            Arc((2.3, 6.3), 2.7, 228.0, 280.0),
        ],
        6 => &[
            Arc((2.5, 6.4), 2.6, 0.0, 360.0),
            Line((0.25, 5.1), (3.3, 0.0)),
        ],
        7 => &[Line((0.0, 0.0), (5.0, 0.0)), Line((5.0, 0.0), (1.6, 9.0))],
        8 => &[
            Arc((2.5, 2.1), 2.1, 0.0, 360.0),
            Arc((2.5, 6.6), 2.4, 0.0, 360.0),
        ],
        _ => &[
            Arc((2.5, 2.6), 2.6, 0.0, 360.0),
            Line((4.75, 3.9), (1.7, 9.0)),
        ],
    }
}

const PLUS_W: f32 = 4.8;
const PLUS: &[Stroke] = &[Line((0.0, 4.7), (4.8, 4.7)), Line((2.4, 2.3), (2.4, 7.1))];

fn number_distance(count: u8, at: (f32, f32), centre: (f32, f32)) -> f32 {
    let top = centre.1 - DIGIT_H / 2.0;
    if count <= 9 {
        let shift = if count == 1 { 0.5 } else { 0.0 };
        let left = centre.0 - DIGIT_W / 2.0 + shift;
        return strokes_distance(digit(count), (at.0 - left, at.1 - top));
    }
    let gap = STROKE + 1.3;
    let left = centre.0 - (DIGIT_W + gap + PLUS_W) / 2.0;
    let nine = strokes_distance(digit(9), (at.0 - left, at.1 - top));
    let plus = strokes_distance(PLUS, (at.0 - left - DIGIT_W - gap, at.1 - top));
    nine.min(plus)
}

fn strokes_distance(strokes: &[Stroke], at: (f32, f32)) -> f32 {
    strokes
        .iter()
        .map(|stroke| match *stroke {
            Line(from, to) => line_distance(at, from, to),
            Arc(centre, radius, start, sweep) => arc_distance(at, centre, radius, start, sweep),
        })
        .fold(f32::INFINITY, f32::min)
        - STROKE / 2.0
}

fn line_distance(at: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (px, py) = (at.0 - from.0, at.1 - from.1);
    let along = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - dx * along).hypot(py - dy * along)
}

fn arc_distance(at: (f32, f32), centre: (f32, f32), radius: f32, start: f32, sweep: f32) -> f32 {
    let (px, py) = (at.0 - centre.0, at.1 - centre.1);
    let angle = (py.atan2(px).to_degrees() - start).rem_euclid(360.0);
    if angle <= sweep {
        return (px.hypot(py) - radius).abs();
    }
    let end = |degrees: f32| {
        let radians = degrees.to_radians();
        (px - radius * radians.cos()).hypot(py - radius * radians.sin())
    };
    end(start).min(end(start + sweep))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAST: u8 = OPEN_FRAMES - 1;

    fn pixel(frame: &Frame, x: u32, y: u32) -> ([u8; 3], u8) {
        let i = ((y * frame.width + x) * 4) as usize;
        let px = &frame.rgba[i..i + 4];
        ([px[0], px[1], px[2]], px[3])
    }

    fn alpha(frame: &Frame, x: u32, y: u32) -> u8 {
        pixel(frame, x, y).1
    }

    const STEPS: [u32; 4] = [5, 17, 29, 41];
    const HIGH: u32 = 11;
    const LOW: u32 = 24;

    fn faint(value: u8) -> bool {
        (60..90).contains(&value)
    }

    #[test]
    fn idle_and_empty_are_template_ink_of_one_height() {
        let idle = render(Glyph::Idle, true);
        assert!(idle.template);
        assert_eq!(idle.rgba.len(), (idle.width * idle.height * 4) as usize);
        assert!(idle.rgba.chunks(4).all(|px| px[..3] == [0, 0, 0]));
        let empty = render(Glyph::Empty, true);
        assert_eq!(empty.width, idle.width);
        for (step, x) in STEPS.into_iter().enumerate() {
            for y in [HIGH, LOW] {
                assert_eq!(alpha(&idle, x, y) == 255, step < 2, "step {step}");
                assert!(step < 2 || faint(alpha(&idle, x, y)));
                assert!(faint(alpha(&empty, x, y)), "nothing is finished");
            }
            assert_eq!(alpha(&idle, x, 7), 0, "clear above the steps");
            assert_eq!(alpha(&idle, x, 28), 0, "and below");
        }
    }

    #[test]
    fn work_fills_the_current_step_from_the_bottom() {
        let start = render(Glyph::Working(0), true);
        assert!(start.template);
        assert!(faint(alpha(&start, STEPS[2], LOW)));
        let half = render(Glyph::Working(WORK_FRAMES / 3), true);
        assert_eq!(alpha(&half, STEPS[2], LOW), 255);
        assert!(faint(alpha(&half, STEPS[2], HIGH)));
        let held = render(Glyph::Working(WORK_FRAMES - 1), true);
        assert_eq!(alpha(&held, STEPS[2], HIGH), 255, "then holds full");
        assert!(faint(alpha(&held, STEPS[3], LOW)), "the planned step waits");
    }

    #[test]
    fn the_amber_step_opens_around_the_number() {
        let closed = render(Glyph::Needs { count: 3, open: 0 }, true);
        let open = render(
            Glyph::Needs {
                count: 3,
                open: LAST,
            },
            true,
        );
        assert!(!open.template);
        assert_eq!(closed.width, open.width, "the icon takes its width at once");
        assert!(open.width > render(Glyph::Idle, true).width);

        let amber = |frame: &Frame| {
            (0..frame.width)
                .filter(|x| pixel(frame, *x, 11).0 == AMBER)
                .count()
        };
        assert!(amber(&open) > amber(&closed));
        let number = |frame: &Frame| frame.rgba.chunks(4).filter(|px| px[..3] == NUMBER).count();
        assert_eq!(number(&closed), 0, "no number before there is room");
        assert!(number(&open) > 0);
        assert!(
            open.rgba.chunks(4).all(|px| px[0] >= px[2] || px[3] == 0),
            "ink, amber and the dark number only"
        );

        assert_eq!(pixel(&closed, open.width - 5, 18).0, [255; 3], "white ink");
        assert!(alpha(&open, STEPS[0], 18) < 255, "finished steps step back");
        let light = render(
            Glyph::Needs {
                count: 3,
                open: LAST,
            },
            false,
        );
        assert_eq!(
            pixel(&light, STEPS[0], 18).0,
            [0; 3],
            "black on a light bar"
        );
    }

    #[test]
    fn every_count_has_its_own_glyph_inside_the_step() {
        let frames: Vec<Frame> = (1..=10)
            .map(|count| render(Glyph::Needs { count, open: LAST }, true))
            .collect();
        for (i, frame) in frames.iter().enumerate() {
            assert!(frames[..i].iter().all(|other| other.rgba != frame.rgba));
            for x in 0..frame.width {
                for y in [9, 10, 25, 26] {
                    assert_ne!(pixel(frame, x, y).0, NUMBER, "count {}", i + 1);
                }
            }
        }
        assert!(frames[9].width > frames[8].width, "9+ needs more room");
    }
}
