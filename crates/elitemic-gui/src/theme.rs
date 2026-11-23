//! EliteSIP "Graphite" look: neutral surfaces with a soft vertical gradient and a light top
//! edge, radii 12 (surfaces) and 8 (controls), green switches, champagne brand mark.
//! Colours are the Windows client's `Palette.Dark.xaml` / `Palette.Light.xaml` values.

use eframe::egui::{
    self, Color32, ColorImage, Context, CornerRadius, FontFamily, FontId, Shadow, Stroke, TextStyle, TextureHandle, TextureOptions, Visuals,
};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

const fn black(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(0, 0, 0, alpha)
}

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub surface: [Color32; 2],
    pub control: [Color32; 2],
    pub hover: [Color32; 2],
    pub pressed: [Color32; 2],
    pub edge: Color32,
    pub line: Color32,
    pub field: Color32,
    pub ink: Color32,
    pub sub: Color32,
    pub faint: Color32,
    pub green: Color32,
    pub switch_on: Color32,
    pub track: Color32,
    pub knob: Color32,
    pub warning: Color32,
    pub failure: Color32,
    pub champagne: Color32,
    pub focus: Color32,
    pub status_ok: Color32,
    pub status_wait: Color32,
    pub bar_open: Color32,
    pub bar_closed: Color32,
    pub shadow: Color32,
}

pub const DARK: Palette = Palette {
    dark: true,
    window: rgb(0x191919),
    surface: [rgb(0x363636), rgb(0x2b2b2b)],
    control: [rgb(0x3c3c3c), rgb(0x323232)],
    hover: [rgb(0x444444), rgb(0x393939)],
    pressed: [rgb(0x222222), rgb(0x282828)],
    edge: white(0x20),
    line: white(0x13),
    field: rgb(0x202020),
    ink: rgb(0xf2f2f2),
    sub: rgb(0xbcbcbc),
    faint: rgb(0x8a8a8a),
    green: rgb(0x78cd61),
    switch_on: rgb(0x468d35),
    track: rgb(0x484848),
    knob: rgb(0xeeeeee),
    warning: rgb(0xe6b563),
    failure: rgb(0xff99a4),
    champagne: rgb(0xd8c6a5),
    focus: rgb(0x4cc2ff),
    status_ok: rgb(0x6ccb5f),
    status_wait: rgb(0xfca02e),
    bar_open: rgb(0x78cd61),
    bar_closed: rgb(0x5a5a5a),
    shadow: black(0x30),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    window: rgb(0xf1f1f1),
    surface: [rgb(0xffffff), rgb(0xe9e9e9)],
    control: [rgb(0xffffff), rgb(0xe8e8e8)],
    hover: [rgb(0xffffff), rgb(0xeeeeee)],
    pressed: [rgb(0xd4d4d4), rgb(0xdedede)],
    edge: white(0xd0),
    line: black(0x13),
    field: rgb(0xf9f9f9),
    ink: rgb(0x242424),
    sub: rgb(0x5f5f5f),
    faint: rgb(0x7a7a7a),
    green: rgb(0x168016),
    switch_on: rgb(0x168016),
    track: rgb(0xc8c8c8),
    knob: rgb(0xffffff),
    warning: rgb(0x975b00),
    failure: rgb(0xc42b1c),
    champagne: rgb(0x8f784c),
    focus: rgb(0x0078d4),
    status_ok: rgb(0x0f7b0f),
    status_wait: rgb(0xc4600c),
    bar_open: rgb(0x2a9a2a),
    bar_closed: rgb(0xc2c2c2),
    shadow: black(0x24),
};

pub const RADIUS_SURFACE: u8 = 12;
pub const RADIUS_CONTROL: u8 = 8;

pub fn strong() -> FontFamily {
    FontFamily::Name("strong".into())
}

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, strong())
}

/// The palette plus the gradient textures it needs, built once per palette.
pub struct Theme {
    pub p: Palette,
    pub surface: TextureHandle,
    pub control: TextureHandle,
    pub hover: TextureHandle,
    pub pressed: TextureHandle,
}

fn gradient(ctx: &Context, name: &str, [top, bottom]: [Color32; 2]) -> TextureHandle {
    // Two texels sampled linearly between their centres give an exact vertical gradient.
    ctx.load_texture(name, ColorImage::new([1, 2], vec![top, bottom]), TextureOptions::LINEAR)
}

impl Theme {
    pub fn new(ctx: &Context, p: Palette) -> Self {
        let theme = Self {
            p,
            surface: gradient(ctx, "surface", p.surface),
            control: gradient(ctx, "control", p.control),
            hover: gradient(ctx, "hover", p.hover),
            pressed: gradient(ctx, "pressed", p.pressed),
        };
        theme.apply(ctx);
        theme
    }

    pub fn soft_shadow(&self) -> Shadow {
        Shadow { offset: [0, 2], blur: 8, spread: 0, color: self.p.shadow }
    }

    fn apply(&self, ctx: &Context) {
        let p = &self.p;
        let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
        v.panel_fill = p.window;
        v.window_fill = p.surface[1];
        v.window_stroke = Stroke::new(1.0, p.line);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = Shadow { offset: [0, 5], blur: 16, spread: 0, color: p.shadow };
        v.popup_shadow = v.window_shadow;
        v.extreme_bg_color = p.field;
        v.faint_bg_color = p.field;
        v.override_text_color = None;
        v.selection.bg_fill = p.focus.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, p.ink);
        v.hyperlink_color = p.focus;
        v.warn_fg_color = p.warning;
        v.error_fg_color = p.failure;
        for (w, fill) in [
            (&mut v.widgets.noninteractive, p.field),
            (&mut v.widgets.inactive, p.control[1]),
            (&mut v.widgets.hovered, p.hover[1]),
            (&mut v.widgets.active, p.pressed[1]),
            (&mut v.widgets.open, p.hover[1]),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, p.line);
            w.corner_radius = CornerRadius::same(RADIUS_CONTROL);
            w.fg_stroke = Stroke::new(1.0, p.ink);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.sub);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
        ctx.set_visuals_of(if p.dark { egui::Theme::Dark } else { egui::Theme::Light }, v);

        let theme = if p.dark { egui::Theme::Dark } else { egui::Theme::Light };
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (TextStyle::Small, body(11.5)),
                (TextStyle::Body, body(13.0)),
                (TextStyle::Button, body(13.0)),
                (TextStyle::Heading, bold(17.0)),
                (TextStyle::Monospace, FontId::monospace(12.0)),
            ]
            .into();
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.interact_size.y = 28.0;
            style.spacing.combo_height = 320.0;
            style.interaction.selectable_labels = false;
        });
    }
}
