//! The EliteMic mark: the EliteSIP crown over a studio microphone, drawn in the same
//! champagne line as EliteSIP's crown-over-headset (`BrandMark.swift`), in a 32×32 grid, y down.

use eframe::egui::{pos2, Color32, Painter, Pos2, Rect, Shape, Stroke};

pub const LINE_WIDTH: f32 = 2.3;
// Match the transparent border of the EliteSIP launcher tile.
const TILE_INSET: f32 = 1.0 / 80.0;

enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
}

use Seg::*;

const PATH: &[Seg] = &[
    // Crown.
    Move(10.5, 6.3),
    Line(9.6, 1.2),
    Line(13.3, 3.6),
    Line(16.0, 0.6),
    Line(18.7, 3.6),
    Line(22.4, 1.2),
    Line(21.5, 6.3),
    // Capsule.
    Move(12.5, 13.0),
    Cubic(12.5, 8.33, 19.5, 8.33, 19.5, 13.0),
    Line(19.5, 18.0),
    Cubic(19.5, 22.67, 12.5, 22.67, 12.5, 18.0),
    Line(12.5, 13.0),
    // Cradle.
    Move(7.5, 15.0),
    Cubic(7.5, 27.0, 24.5, 27.0, 24.5, 15.0),
    // Stem and base.
    Move(16.0, 24.0),
    Line(16.0, 29.5),
    Move(11.0, 29.5),
    Line(21.0, 29.5),
];

/// The mark flattened into polylines in grid units.
pub fn polylines() -> Vec<Vec<Pos2>> {
    const STEPS: usize = 12;
    let mut lines: Vec<Vec<Pos2>> = Vec::new();
    let mut at = Pos2::ZERO;
    for seg in PATH {
        match *seg {
            Move(x, y) => {
                at = pos2(x, y);
                lines.push(vec![at]);
            }
            Line(x, y) => at = pos2(x, y),
            Cubic(c1x, c1y, c2x, c2y, x, y) => {
                let (p0, c1, c2, p1) = (at, pos2(c1x, c1y), pos2(c2x, c2y), pos2(x, y));
                let line = lines.last_mut().unwrap();
                for i in 1..STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    line.push(pos2(a * p0.x + b * c1.x + c * c2.x + d * p1.x, a * p0.y + b * c1.y + c * c2.y + d * p1.y));
                }
                at = p1;
            }
        }
        if !matches!(seg, Move(..)) {
            lines.last_mut().unwrap().push(at);
        }
    }
    lines
}

pub fn paint(painter: &Painter, rect: Rect, color: Color32) {
    let scale = rect.width().min(rect.height()) / 32.0;
    let stroke = Stroke::new(LINE_WIDTH * scale, color);
    for line in polylines() {
        let points = line.into_iter().map(|p| rect.min + p.to_vec2() * scale).collect();
        painter.add(Shape::line(points, stroke));
    }
}

/// Window icon: the mark in champagne on a dark graphite tile, rasterised without a GPU.
pub fn icon_rgba(size: usize) -> Vec<u8> {
    raster(size, 0.18, true, [0xd8, 0xc6, 0xa5])
}

/// Tray icon: the mark alone on a transparent background, in the state colour.
pub fn mark_rgba(size: usize, rgb: [u8; 3]) -> Vec<u8> {
    raster(size, 0.055, false, rgb)
}

fn raster(size: usize, inset: f32, tile: bool, mark: [u8; 3]) -> Vec<u8> {
    let lines = polylines();
    let scale = size as f32 / 32.0;
    let inset = inset * size as f32;
    let mark_scale = (size as f32 - 2.0 * inset) / 32.0;
    let segments: Vec<(Pos2, Pos2)> = lines
        .iter()
        .flat_map(|l| l.windows(2).map(|w| (w[0], w[1])))
        .map(|(a, b)| (pos2(inset + a.x * mark_scale, inset + a.y * mark_scale), pos2(inset + b.x * mark_scale, inset + b.y * mark_scale)))
        .collect();
    // Alone the line has to carry the icon at 16-24 px: a little heavier than on the tile.
    let half = LINE_WIDTH * mark_scale * if tile { 0.5 } else { 0.6 };
    let tile_inset = size as f32 * TILE_INSET;
    let radius = 7.0 * scale;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let s = size as f32;
            let d = segments.iter().map(|&(a, b)| distance_to_segment(p, a, b)).fold(f32::MAX, f32::min);
            let ink = (half - d + 0.5).clamp(0.0, 1.0);
            let i = (y * size + x) * 4;
            if tile {
                let cx = p.x.clamp(tile_inset + radius, s - tile_inset - radius);
                let cy = p.y.clamp(tile_inset + radius, s - tile_inset - radius);
                let coverage = (radius - p.distance(pos2(cx, cy)) + 0.5).clamp(0.0, 1.0);
                let t = p.y / s;
                let base = 0x3a as f32 * (1.0 - t) + 0x1c as f32 * t;
                for c in 0..3 {
                    rgba[i + c] = (base * (1.0 - ink) + mark[c] as f32 * ink) as u8;
                }
                rgba[i + 3] = (coverage * 255.0) as u8;
            } else {
                rgba[i..i + 3].copy_from_slice(&mark);
                rgba[i + 3] = (ink * 255.0) as u8;
            }
        }
    }
    rgba
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Scalable icon for the desktop menu: the same tile and mark as `icon_rgba`.
pub fn icon_svg() -> String {
    let inset = 0.18 * 32.0;
    let scale = (32.0 - 2.0 * inset) / 32.0;
    let paths: Vec<String> = polylines()
        .iter()
        .map(|line| {
            let points: Vec<String> = line.iter().map(|p| format!("{:.2},{:.2}", inset + p.x * scale, inset + p.y * scale)).collect();
            format!("<polyline points=\"{}\"/>", points.join(" "))
        })
        .collect();
    format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 32\" width=\"256\" height=\"256\">",
            "<defs><linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"#3a3a3a\"/><stop offset=\"1\" stop-color=\"#1c1c1c\"/></linearGradient></defs>",
            "<rect x=\"{tile_inset}\" y=\"{tile_inset}\" width=\"{tile_size}\" height=\"{tile_size}\" rx=\"7\" fill=\"url(#g)\"/>",
            "<g fill=\"none\" stroke=\"#d8c6a5\" stroke-width=\"{:.3}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</g></svg>\n"
        ),
        LINE_WIDTH * scale,
        paths.join(""),
        tile_inset = TILE_INSET * 32.0,
        tile_size = 32.0 * (1.0 - 2.0 * TILE_INSET),
    )
}
