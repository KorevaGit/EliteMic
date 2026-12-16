//! The platform UI font, like EliteSIP (SF on macOS, Segoe UI on Windows): Ubuntu on Mint,
//! Noto or DejaVu on Debian. egui's bundled font stays as the last fallback.

use std::fs;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontTweak};
use eframe::epaint::text::VariationCoords;

const REGULAR: &[&str] = &[
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu[wdth,wght].ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
];

const STRONG: &[&str] = &[
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu[wdth,wght].ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "C:\\Windows\\Fonts\\seguisb.ttf",
    "C:\\Windows\\Fonts\\segoeuib.ttf",
];

/// Windows is not always on C:.
fn located(path: &str) -> String {
    match (path.strip_prefix(r"C:\Windows"), std::env::var("SystemRoot")) {
        (Some(rest), Ok(root)) if cfg!(windows) => format!("{root}{rest}"),
        _ => path.to_string(),
    }
}

fn load(paths: &[&str], weight: f32) -> Option<FontData> {
    paths.iter().find_map(|path| {
        let data = FontData::from_owned(fs::read(located(path)).ok()?);
        let variable = data.variation_axes().iter().any(|axis| axis.tag == "wght");
        Some(if variable { data.tweak(FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..Default::default() }) } else { data })
    })
}

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut strong = fallback.clone();
    if let Some(regular) = load(REGULAR, 400.0) {
        fonts.font_data.insert("system".into(), regular.into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
        strong.insert(0, "system".into());
    }
    if let Some(bold) = load(STRONG, 590.0) {
        fonts.font_data.insert("system-strong".into(), bold.into());
        strong.insert(0, "system-strong".into());
    }
    fonts.families.insert(crate::theme::strong(), strong);
    ctx.set_fonts(fonts);
}
