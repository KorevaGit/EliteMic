//! The live strip: the last few seconds of the denoised microphone level, one bar per 50 ms,
//! green where it reached the trainer and grey where it was muted, with the learned voice
//! level and the threshold drawn across it. The state word and the legend sit on its top line.

use std::collections::VecDeque;

use eframe::egui::{pos2, vec2, Align2, Color32, CornerRadius, Rect, Response, Sense, Shape, Stroke, Ui};
use elitemic_host::link::Sample;

use crate::theme::{body, bold, Theme};

pub const FRAMES_PER_BAR: usize = 5;
pub const KEEP_FRAMES: usize = 1000;
const LO_DB: f32 = -66.0;
const HI_DB: f32 = -6.0;

pub struct Strip<'a> {
    pub history: &'a VecDeque<Sample>,
    pub speaker_db: Option<f32>,
    pub threshold_db: f32,
    pub bypass: bool,
    pub live: bool,
    pub state: (Color32, &'a str),
}

pub fn strip(ui: &mut Ui, theme: &Theme, s: &Strip) -> Response {
    let p = &theme.p;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(8), p.field);

    let top = rect.top() + 15.0;
    painter.circle_filled(pos2(rect.left() + 14.0, top), 4.0, s.state.0);
    painter.text(pos2(rect.left() + 24.0, top), Align2::LEFT_CENTER, s.state.1, bold(12.0), p.ink);
    let mut x = rect.right() - 12.0;
    for (color, text) in [(p.bar_closed, "приглушено"), (p.bar_open, "в запись")] {
        let galley = painter.layout_no_wrap(text.into(), body(11.0), p.sub);
        x -= galley.size().x;
        painter.galley(pos2(x, top - galley.size().y / 2.0), galley, p.sub);
        x -= 13.0;
        painter.rect_filled(Rect::from_center_size(pos2(x + 4.5, top), vec2(8.0, 8.0)), CornerRadius::same(2), color);
        x -= 10.0;
    }

    let plot = Rect::from_min_max(pos2(rect.left() + 12.0, rect.top() + 34.0), rect.max - vec2(46.0, 10.0));
    let y = |db: f32| plot.bottom() - ((db - LO_DB) / (HI_DB - LO_DB)).clamp(0.0, 1.0) * plot.height();
    painter.hline(plot.x_range(), plot.bottom() + 0.5, Stroke::new(1.0, p.line));
    let step = 3.5;
    let bars = (plot.width() / step) as usize;
    let frames: Vec<&Sample> = s.history.iter().rev().collect();
    for (i, chunk) in frames.chunks(FRAMES_PER_BAR).take(bars).enumerate() {
        let level = chunk.iter().map(|f| f.level_db).fold(f32::MIN, f32::max);
        let open = chunk.iter().filter(|f| f.open).count() * 2 > chunk.len();
        let color = if s.bypass {
            p.sub.gamma_multiply(0.55)
        } else if open {
            p.bar_open
        } else {
            p.bar_closed
        };
        let x = plot.right() - i as f32 * step - 2.0;
        let top = y(level).min(plot.bottom() - 1.0);
        painter.rect_filled(Rect::from_x_y_ranges(x..=x + 2.0, top..=plot.bottom()), CornerRadius::same(1), color);
    }
    if s.bypass || !s.live {
        return response;
    }
    let label_x = plot.right() + 8.0;
    let threshold_y = y(s.threshold_db);
    if let Some(speaker) = s.speaker_db {
        let speaker_y = y(speaker);
        painter.add(Shape::line_segment([pos2(plot.left(), speaker_y), pos2(plot.right(), speaker_y)], Stroke::new(1.0, p.champagne)));
        painter.text(pos2(label_x, speaker_y), Align2::LEFT_CENTER, "вы", body(11.5), p.champagne);
        let label_y = if (threshold_y - speaker_y).abs() < 13.0 { speaker_y + 13.0 } else { threshold_y };
        painter.extend(Shape::dashed_line(&[pos2(plot.left(), threshold_y), pos2(plot.right(), threshold_y)], Stroke::new(1.0, p.sub), 4.0, 3.0));
        painter.text(pos2(label_x, label_y), Align2::LEFT_CENTER, "порог", body(11.5), p.sub);
    }
    response
}
