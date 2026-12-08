use std::ops::RangeInclusive;

use eframe::egui::{
    self, epaint::RectShape, pos2, vec2, Color32, CornerRadius, EventFilter, Key, Margin, Painter, Rect, Response, RichText,
    Role, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, WidgetInfo,
};

use crate::theme::{body, Theme, RADIUS_CONTROL, RADIUS_SURFACE};

const UV: Rect = Rect { min: pos2(0.5, 0.25), max: pos2(0.5, 0.75) };

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

fn gradient(rect: Rect, radius: u8, texture: &TextureHandle) -> Shape {
    RectShape::filled(rect, CornerRadius::same(radius), Color32::WHITE).with_texture(texture.id(), UV).into()
}

/// The 1 px light line along the top of every raised surface.
fn edge(rect: Rect, radius: u8, color: Color32) -> Shape {
    let inset = radius as f32 * 0.55;
    Shape::line_segment([pos2(rect.left() + inset, rect.top() + 0.5), pos2(rect.right() - inset, rect.top() + 0.5)], Stroke::new(1.0, color))
}

pub fn raised(painter: &Painter, theme: &Theme, rect: Rect, radius: u8, texture: &TextureHandle, shadow: bool) {
    if shadow {
        painter.add(theme.soft_shadow().as_shape(rect, CornerRadius::same(radius)));
    }
    painter.add(gradient(rect, radius, texture));
    painter.add(edge(rect, radius, theme.p.edge));
}

fn focus_ring(painter: &Painter, theme: &Theme, rect: Rect, radius: u8) {
    painter.rect_stroke(rect.expand(2.0), CornerRadius::same(radius + 2), Stroke::new(2.0, theme.p.focus), StrokeKind::Outside);
}

/// A raised surface with the gradient and top edge, like EliteSIP's settings groups.
pub fn card<R>(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Ui) -> R) -> R {
    let background = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    let rect = inner.response.rect;
    ui.painter().set(background, Shape::Vec(vec![gradient(rect, RADIUS_SURFACE, &theme.surface), edge(rect, RADIUS_SURFACE, theme.p.edge)]));
    inner.inner
}

pub fn caption(ui: &mut Ui, color: Color32, text: impl Into<String>) {
    ui.label(RichText::new(text).font(body(12.0)).color(color));
}

pub fn switch(ui: &mut Ui, theme: &Theme, on: &mut bool, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let (enabled, value) = (ui.is_enabled(), *on);
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, value, label));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let p = &theme.p;
    let painter = ui.painter();
    let mut track = lerp_color(p.track, p.switch_on, t);
    if response.hovered() {
        track = lerp_color(track, p.knob, 0.08);
    }
    painter.rect_filled(rect, CornerRadius::same(11), track);
    let center = pos2(egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t), rect.center().y);
    painter.circle_filled(center + vec2(0.0, 1.0), 9.0, p.shadow);
    painter.circle_filled(center, 9.0, p.knob);
    if response.has_focus() {
        focus_ring(painter, theme, rect, 11);
    }
    response
}

pub fn button(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), body(13.0), theme.p.ink);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, 28.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let pressed = response.is_pointer_button_down_on();
    let texture = if pressed {
        &theme.pressed
    } else if response.hovered() {
        &theme.hover
    } else {
        &theme.control
    };
    let painter = ui.painter();
    raised(painter, theme, rect, RADIUS_CONTROL, texture, !pressed);
    let offset = vec2(0.0, if pressed { 1.0 } else { 0.0 });
    painter.galley(rect.center() - galley.size() / 2.0 + offset, galley, theme.p.ink);
    if response.has_focus() {
        focus_ring(painter, theme, rect, RADIUS_CONTROL);
    }
    response
}

/// One option of a segmented row: looks pressed while selected.
pub fn choice(ui: &mut Ui, theme: &Theme, text: &str, width: f32, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, text));
    let texture = if selected || response.is_pointer_button_down_on() {
        &theme.pressed
    } else if response.hovered() {
        &theme.hover
    } else {
        &theme.control
    };
    let painter = ui.painter();
    raised(painter, theme, rect, RADIUS_CONTROL, texture, !selected);
    let color = if selected { theme.p.ink } else { theme.p.sub };
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, body(12.5), color);
    if response.has_focus() {
        focus_ring(painter, theme, rect, RADIUS_CONTROL);
    }
    response
}

pub fn slider(ui: &mut Ui, theme: &Theme, width: f32, value: &mut f32, range: RangeInclusive<f32>, step: f32, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let rail = Rect::from_x_y_ranges(rect.left() + 9.0..=rect.right() - 9.0, rect.center().y - 2.0..=rect.center().y + 2.0);
    let snap = |v: f32| ((v / step).round() * step).clamp(lo, hi);
    let mut wanted = None;
    if let Some(pos) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
        wanted = Some(snap(lo + (pos.x - rail.left()) / rail.width() * (hi - lo)));
    }
    if response.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, EventFilter { horizontal_arrows: true, ..Default::default() }));
        let delta = ui.input(|i| i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32);
        if delta != 0.0 {
            wanted = Some(snap(*value + delta * step));
        }
    }
    if let Some(v) = wanted.filter(|v| *v != *value) {
        *value = v;
        response.mark_changed();
    }
    let (enabled, current) = (ui.is_enabled(), *value as f64);
    response.widget_info(|| WidgetInfo::slider(enabled, current, label));
    let p = &theme.p;
    let painter = ui.painter();
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let x = egui::lerp(rail.x_range(), t);
    painter.rect_filled(rail, CornerRadius::same(2), p.track);
    painter.rect_filled(Rect::from_x_y_ranges(rail.left()..=x, rail.y_range()), CornerRadius::same(2), p.switch_on);
    let knob = pos2(x, rect.center().y);
    painter.circle_filled(knob + vec2(0.0, 1.0), 8.0, p.shadow);
    painter.circle_filled(knob, 8.0, if response.hovered() || response.dragged() { lerp_color(p.knob, p.ink, 0.06) } else { p.knob });
    if response.has_focus() {
        painter.circle_stroke(knob, 10.0, Stroke::new(2.0, p.focus));
    }
    response
}



#[derive(Clone, Copy)]
#[cfg_attr(windows, allow(dead_code))]
pub enum Glyph {
    Reset,
    Tune,
    Window,
    Power,
    Quit,
    Check,
    Minimize,
    Close,
}

pub fn glyph(painter: &Painter, center: egui::Pos2, glyph: Glyph, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    match glyph {
        Glyph::Reset => {
            // Clockwise circular arrow, gap on the upper right, head at the end of travel.
            let r = 6.0;
            let (from, to) = (-30.0f32, 250.0f32);
            let points: Vec<_> = (0..=28)
                .map(|i| {
                    let a = (from + (to - from) * i as f32 / 28.0).to_radians();
                    center + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            let end = *points.last().unwrap();
            painter.add(Shape::line(points, stroke));
            let a = to.to_radians();
            let tangent = vec2(-a.sin(), a.cos());
            let normal = vec2(a.cos(), a.sin());
            let back = -tangent * 3.6;
            painter.add(Shape::line(vec![end + back + normal * 2.6, end + tangent * 0.6, end + back - normal * 2.6], stroke));
        }
        Glyph::Tune => {
            for (dy, knob) in [(-5.0, 2.5), (0.0, -2.5), (5.0, 1.0)] {
                painter.hline(center.x - 7.0..=center.x + 7.0, center.y + dy, stroke);
                painter.circle_filled(center + vec2(knob, dy), 2.6, color);
            }
        }
        Glyph::Window => {
            let screen = Rect::from_center_size(center - vec2(0.0, 1.5), vec2(14.0, 10.0));
            painter.rect_stroke(screen, CornerRadius::same(2), stroke, StrokeKind::Middle);
            painter.line_segment([center + vec2(0.0, 3.5), center + vec2(0.0, 6.0)], stroke);
            painter.line_segment([center + vec2(-3.5, 6.5), center + vec2(3.5, 6.5)], stroke);
        }
        Glyph::Power => {
            let r = 6.0;
            let points: Vec<_> = (0..=24)
                .map(|i| {
                    let a = (-55.0f32 + 290.0 * i as f32 / 24.0 - 90.0).to_radians();
                    center + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            painter.line_segment([center - vec2(0.0, 7.5), center - vec2(0.0, 1.0)], stroke);
        }
        Glyph::Quit => {
            // A door with an arrow leaving it.
            painter.add(Shape::line(vec![center + vec2(1.0, -6.5), center + vec2(-6.0, -6.5), center + vec2(-6.0, 6.5), center + vec2(1.0, 6.5)], stroke));
            painter.line_segment([center + vec2(-2.0, 0.0), center + vec2(7.0, 0.0)], stroke);
            painter.add(Shape::line(vec![center + vec2(4.0, -3.0), center + vec2(7.0, 0.0), center + vec2(4.0, 3.0)], stroke));
        }
        Glyph::Check => {
            painter.add(Shape::line(vec![center + vec2(-5.0, 0.0), center + vec2(-1.5, 3.5), center + vec2(5.0, -3.5)], stroke));
        }
        // Window controls: the 12 px canvas and 1.2 px line of EliteSIP's CaptionGlyph.
        Glyph::Minimize => {
            painter.line_segment([center + vec2(-5.0, 0.0), center + vec2(5.0, 0.0)], Stroke::new(1.2, color));
        }
        Glyph::Close => {
            let s = Stroke::new(1.2, color);
            painter.line_segment([center + vec2(-5.0, -5.0), center + vec2(5.0, 5.0)], s);
            painter.line_segment([center + vec2(5.0, -5.0), center + vec2(-5.0, 5.0)], s);
        }
    }
}

/// A square raised button with a drawn glyph; `on` keeps it pressed-looking (toggles).
pub fn icon_button(ui: &mut Ui, theme: &Theme, g: Glyph, on: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let pressed = on || response.is_pointer_button_down_on();
    let texture = if pressed {
        &theme.pressed
    } else if response.hovered() {
        &theme.hover
    } else {
        &theme.control
    };
    let painter = ui.painter();
    raised(painter, theme, rect, RADIUS_CONTROL, texture, !pressed);
    glyph(painter, rect.center(), g, if on { theme.p.ink } else { theme.p.sub });
    if response.has_focus() {
        focus_ring(painter, theme, rect, RADIUS_CONTROL);
    }
    response
}

/// A flat row of the tray menu, like EliteSIP's `Button.tray-menu`: glyph, label, optional tick.
#[cfg_attr(windows, allow(dead_code))]
pub fn menu_row(ui: &mut Ui, theme: &Theme, g: Glyph, text: &str, checked: Option<bool>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| match checked {
        Some(on) => WidgetInfo::selected(Role::CheckBox, enabled, on, text),
        None => WidgetInfo::labeled(Role::MenuItem, enabled, text),
    });
    let p = &theme.p;
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, CornerRadius::same(RADIUS_CONTROL), p.hover[1]);
    }
    glyph(painter, pos2(rect.left() + 18.0, rect.center().y), g, p.sub);
    painter.text(pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, text, body(13.0), p.ink);
    if checked == Some(true) {
        glyph(painter, pos2(rect.right() - 16.0, rect.center().y), Glyph::Check, p.green);
    }
    response
}

#[cfg_attr(windows, allow(dead_code))]
pub fn separator(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(rect.left() + 6.0..=rect.right() - 6.0, rect.center().y, Stroke::new(1.0, theme.p.line));
}

/// A window control of the drawn caption (38×32, flat; close turns red like EliteSIP).
pub fn caption_button(ui: &mut Ui, theme: &Theme, g: Glyph, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(38.0, 32.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let p = &theme.p;
    let close = matches!(g, Glyph::Close);
    let hot = response.hovered() || response.is_pointer_button_down_on();
    if hot {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, if close { Color32::from_rgb(0xb8, 0x33, 0x33) } else { p.hover[1] });
    }
    glyph(ui.painter(), rect.center(), g, if hot && close { Color32::WHITE } else { p.sub });
    response.on_hover_text(label)
}
