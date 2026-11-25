//! Drawn chrome marks.
//!
//! A font glyph does not fill its em box, so a centered line box still shows
//! a small mark on the wrong part of the bar. These shapes fill one box.

use gpui::{
    AnyElement, FillOptions, FillRule, Hsla, PathBuilder, PathStyle, Pixels, Point, Window, canvas,
    div, point, prelude::*, px,
};

const ICON: f32 = 15.;
/// Half the ink, in unit space. Every mark scales to this reach.
const INK: f32 = 0.38;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Search,
    Plus,
    Minus,
    Close,
    Play,
    Pause,
    Circle,
    Chevron,
    ChevronRight,
    Gear,
    Pencil,
    Code,
    Terminal,
}

#[derive(Clone, Copy)]
enum Anchor {
    Bounds,
    Weight,
}

struct Shape {
    loops: Vec<Vec<(f32, f32)>>,
    hole: bool,
}

/// Header icon. The box is 15px and the ink fills it.
pub(super) fn icon(glyph: &str) -> AnyElement {
    at(glyph, ICON)
}

/// Same ink as [`icon`], for a 22px hit target.
pub(super) fn dense(glyph: &str) -> AnyElement {
    icon(glyph)
}

/// Icon at an explicit size, in pixels.
pub(super) fn at(glyph: &str, size: f32) -> AnyElement {
    let Some(kind) = kind_for(glyph) else {
        return fallback(glyph, size);
    };
    canvas(
        |_, window, _| window.text_style().color,
        move |bounds, color, window, _| paint(kind, bounds.origin, size, color, window),
    )
    .w(px(size))
    .h(px(size))
    .flex_none()
    .into_any_element()
}

fn fallback(glyph: &str, size: f32) -> AnyElement {
    div()
        .w(px(size))
        .h(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.8))
        .line_height(px(size))
        .child(glyph.to_string())
        .into_any_element()
}

fn kind_for(glyph: &str) -> Option<Kind> {
    match glyph {
        "⌕" => Some(Kind::Search),
        "+" => Some(Kind::Plus),
        "-" | "−" | "–" => Some(Kind::Minus),
        "×" => Some(Kind::Close),
        "▶" | "▷" => Some(Kind::Play),
        "‖" => Some(Kind::Pause),
        "○" => Some(Kind::Circle),
        "▾" => Some(Kind::Chevron),
        "▸" => Some(Kind::ChevronRight),
        "⚙" | "⚙\u{FE0E}" | "⚙\u{FE0F}" => Some(Kind::Gear),
        "✎" => Some(Kind::Pencil),
        "code" => Some(Kind::Code),
        "term" => Some(Kind::Terminal),
        _ => None,
    }
}

fn paint(kind: Kind, origin: Point<Pixels>, size: f32, color: Hsla, window: &mut Window) {
    for shape in placed(kind) {
        if let Some(path) = build_shape(&shape, origin, size) {
            window.paint_path(path, color);
        }
    }
}

fn build_shape(shape: &Shape, origin: Point<Pixels>, size: f32) -> Option<gpui::Path<Pixels>> {
    let mut builder = if shape.hole {
        PathBuilder::fill().with_style(PathStyle::Fill(
            FillOptions::default().with_fill_rule(FillRule::EvenOdd),
        ))
    } else {
        PathBuilder::fill()
    };
    for loop_points in &shape.loops {
        let Some((first, rest)) = loop_points.split_first() else {
            continue;
        };
        builder.move_to(map(origin, size, *first));
        for spot in rest {
            builder.line_to(map(origin, size, *spot));
        }
        builder.close();
    }
    builder.build().ok()
}

fn map(origin: Point<Pixels>, size: f32, spot: (f32, f32)) -> Point<Pixels> {
    point(origin.x + px(spot.0 * size), origin.y + px(spot.1 * size))
}

fn placed(kind: Kind) -> Vec<Shape> {
    let (mut shapes, anchor) = raw(kind);
    let (dx, dy) = shift(&shapes, anchor);
    translate(&mut shapes, dx, dy);
    let (x0, y0, x1, y1) = span(&shapes);
    let reach = (0.5 - x0).max(x1 - 0.5).max(0.5 - y0).max(y1 - 0.5);
    if reach > 0.001 {
        scale_about(&mut shapes, 0.5, 0.5, INK / reach);
    }
    shapes
}

fn raw(kind: Kind) -> (Vec<Shape>, Anchor) {
    match kind {
        Kind::Search => (
            vec![
                Shape {
                    loops: vec![disk(0.38, 0.38, 0.26), disk(0.38, 0.38, 0.15)],
                    hole: true,
                },
                Shape {
                    loops: vec![thick((0.56, 0.56), (0.84, 0.84), 0.11)],
                    hole: false,
                },
            ],
            Anchor::Bounds,
        ),
        Kind::Plus => (
            vec![Shape {
                loops: vec![rect(0.16, 0.42, 0.68, 0.16), rect(0.42, 0.16, 0.16, 0.68)],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Minus => (
            vec![Shape {
                loops: vec![rect(0.16, 0.42, 0.68, 0.16)],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Close => (
            vec![Shape {
                loops: vec![
                    thick((0.22, 0.22), (0.78, 0.78), 0.14),
                    thick((0.78, 0.22), (0.22, 0.78), 0.14),
                ],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Play => (
            vec![Shape {
                loops: vec![vec![(0.30, 0.16), (0.30, 0.84), (0.84, 0.50)]],
                hole: false,
            }],
            Anchor::Weight,
        ),
        Kind::Pause => (
            vec![Shape {
                loops: vec![rect(0.26, 0.18, 0.14, 0.64), rect(0.60, 0.18, 0.14, 0.64)],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Circle => (
            vec![Shape {
                loops: vec![disk(0.5, 0.5, 0.36), disk(0.5, 0.5, 0.24)],
                hole: true,
            }],
            Anchor::Bounds,
        ),
        Kind::Chevron => (
            vec![Shape {
                loops: vec![
                    thick((0.16, 0.32), (0.50, 0.68), 0.15),
                    thick((0.50, 0.68), (0.84, 0.32), 0.15),
                ],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::ChevronRight => (
            vec![Shape {
                loops: vec![
                    thick((0.32, 0.16), (0.68, 0.50), 0.15),
                    thick((0.68, 0.50), (0.32, 0.84), 0.15),
                ],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Gear => (
            vec![Shape {
                loops: vec![gear(), disk(0.5, 0.5, 0.14)],
                hole: true,
            }],
            Anchor::Bounds,
        ),
        Kind::Pencil => (
            vec![Shape {
                loops: vec![
                    thick((0.22, 0.78), (0.64, 0.36), 0.15),
                    vec![(0.52, 0.24), (0.84, 0.14), (0.72, 0.46)],
                ],
                hole: false,
            }],
            Anchor::Bounds,
        ),
        Kind::Code => (
            vec![
                Shape {
                    loops: vec![rect(0.18, 0.08, 0.64, 0.84), rect(0.30, 0.24, 0.40, 0.52)],
                    hole: true,
                },
                Shape {
                    loops: vec![rect(0.36, 0.34, 0.26, 0.08), rect(0.36, 0.50, 0.16, 0.08)],
                    hole: false,
                },
            ],
            Anchor::Bounds,
        ),
        Kind::Terminal => (
            vec![
                Shape {
                    loops: vec![rect(0.08, 0.18, 0.84, 0.64), rect(0.20, 0.30, 0.60, 0.40)],
                    hole: true,
                },
                Shape {
                    loops: vec![
                        thick((0.30, 0.40), (0.40, 0.50), 0.08),
                        thick((0.40, 0.50), (0.30, 0.60), 0.08),
                        rect(0.46, 0.54, 0.18, 0.07),
                    ],
                    hole: false,
                },
            ],
            Anchor::Bounds,
        ),
    }
}

fn gear() -> Vec<(f32, f32)> {
    const TEETH: usize = 6;
    let step = std::f32::consts::TAU / TEETH as f32;
    let inset = step * 0.18;
    let mut points = Vec::with_capacity(TEETH * 4);
    for index in 0..TEETH {
        let start = -std::f32::consts::FRAC_PI_2 + index as f32 * step;
        points.push(polar(0.5, 0.5, 0.32, start + inset));
        points.push(polar(0.5, 0.5, 0.48, start + inset));
        points.push(polar(0.5, 0.5, 0.48, start + step - inset));
        points.push(polar(0.5, 0.5, 0.32, start + step - inset));
    }
    points
}

fn disk(cx: f32, cy: f32, radius: f32) -> Vec<(f32, f32)> {
    const STEPS: usize = 28;
    (0..STEPS)
        .map(|index| {
            let turn = index as f32 / STEPS as f32 * std::f32::consts::TAU;
            (cx + radius * turn.cos(), cy + radius * turn.sin())
        })
        .collect()
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Vec<(f32, f32)> {
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

fn thick(from: (f32, f32), to: (f32, f32), width: f32) -> Vec<(f32, f32)> {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = (dx * dx + dy * dy).sqrt().max(0.000_1);
    let nx = -dy / len * width * 0.5;
    let ny = dx / len * width * 0.5;
    vec![
        (from.0 + nx, from.1 + ny),
        (to.0 + nx, to.1 + ny),
        (to.0 - nx, to.1 - ny),
        (from.0 - nx, from.1 - ny),
    ]
}

fn polar(cx: f32, cy: f32, radius: f32, angle: f32) -> (f32, f32) {
    (cx + radius * angle.cos(), cy + radius * angle.sin())
}

fn shift(shapes: &[Shape], anchor: Anchor) -> (f32, f32) {
    match anchor {
        Anchor::Bounds => {
            let (x0, y0, x1, y1) = span(shapes);
            (0.5 - (x0 + x1) / 2., 0.5 - (y0 + y1) / 2.)
        }
        Anchor::Weight => {
            let (x, y, count) = average(shapes);
            (0.5 - x / count, 0.5 - y / count)
        }
    }
}

fn translate(shapes: &mut [Shape], dx: f32, dy: f32) {
    for shape in shapes {
        for loop_points in &mut shape.loops {
            for spot in loop_points {
                spot.0 += dx;
                spot.1 += dy;
            }
        }
    }
}

fn scale_about(shapes: &mut [Shape], cx: f32, cy: f32, scale: f32) {
    for shape in shapes {
        for loop_points in &mut shape.loops {
            for spot in loop_points {
                spot.0 = cx + (spot.0 - cx) * scale;
                spot.1 = cy + (spot.1 - cy) * scale;
            }
        }
    }
}

fn span(shapes: &[Shape]) -> (f32, f32, f32, f32) {
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;
    for shape in shapes {
        for loop_points in &shape.loops {
            for spot in loop_points {
                x0 = x0.min(spot.0);
                y0 = y0.min(spot.1);
                x1 = x1.max(spot.0);
                y1 = y1.max(spot.1);
            }
        }
    }
    (x0, y0, x1, y1)
}

fn average(shapes: &[Shape]) -> (f32, f32, f32) {
    let mut x = 0.0_f32;
    let mut y = 0.0_f32;
    let mut count = 0.0_f32;
    for shape in shapes {
        for loop_points in &shape.loops {
            for spot in loop_points {
                x += spot.0;
                y += spot.1;
                count += 1.;
            }
        }
    }
    (x, y, count.max(1.))
}

#[cfg(test)]
mod tests {
    use super::{Anchor, INK, Kind, average, build_shape, kind_for, placed, span};
    use gpui::{point, px};

    fn build_ok(shapes: &[super::Shape]) -> bool {
        shapes
            .iter()
            .all(|shape| build_shape(shape, point(px(0.), px(0.)), 15.).is_some())
    }

    #[test]
    fn header_glyphs_have_a_drawn_mark() {
        for glyph in [
            "+",
            "−",
            "⚙",
            "⚙\u{FE0E}",
            "⌕",
            "▶",
            "▷",
            "‖",
            "○",
            "×",
            "▾",
            "▸",
            "✎",
            "code",
            "term",
        ] {
            assert!(kind_for(glyph).is_some(), "{glyph} has no mark");
        }
    }

    #[test]
    fn a_mark_stays_inside_a_centered_box() {
        for kind in [
            Kind::Search,
            Kind::Plus,
            Kind::Minus,
            Kind::Close,
            Kind::Play,
            Kind::Pause,
            Kind::Circle,
            Kind::Chevron,
            Kind::ChevronRight,
            Kind::Gear,
            Kind::Pencil,
            Kind::Code,
            Kind::Terminal,
        ] {
            let shapes = placed(kind);
            let (x0, y0, x1, y1) = span(&shapes);
            assert!(
                x0 >= -0.01 && y0 >= -0.01 && x1 <= 1.01 && y1 <= 1.01,
                "{kind:?} left the box at {x0},{y0},{x1},{y1}"
            );
            let reach = (0.5 - x0).max(x1 - 0.5).max(0.5 - y0).max(y1 - 0.5);
            assert!((reach - INK).abs() <= 0.001, "{kind:?} ink reach {reach}");
            let (dx, dy) = super::shift(&shapes, Anchor::Bounds);
            let box_error = dx.abs().max(dy.abs());
            assert!(build_ok(&shapes), "{kind:?} did not build");
            if kind == Kind::Play {
                let (x, y, count) = average(&shapes);
                let weight_error = (x / count - 0.5).abs().max((y / count - 0.5).abs());
                assert!(
                    weight_error <= 0.02,
                    "{kind:?} weight sits at {}",
                    weight_error
                );
            } else {
                assert!(box_error <= 0.02, "{kind:?} center error {box_error}");
            }
            if !matches!(kind, Kind::Minus) {
                assert!(y1 - y0 >= 0.4, "{kind:?} is only {} tall", y1 - y0);
            }
        }
    }
}
