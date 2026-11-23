//! Per-user settings in `~/.config/elitemic/settings` (`%APPDATA%\EliteMic\settings` on
//! Windows), one `key = value` per line.

use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

use elitemic_dsp::Params;

/// Window colours: follow the desktop, or keep one palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    Auto,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Auto, ThemeChoice::Light, ThemeChoice::Dark];

    fn key(self) -> &'static str {
        match self {
            ThemeChoice::Auto => "auto",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub source: Option<String>,
    pub params: Params,
    pub bypass: bool,
    pub theme: ThemeChoice,
}

impl Default for Settings {
    fn default() -> Self {
        Self { source: None, params: Params::default(), bypass: false, theme: ThemeChoice::Auto }
    }
}

#[cfg(windows)]
pub fn path() -> PathBuf {
    env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join("EliteMic").join("settings")
}

#[cfg(unix)]
pub fn path() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("elitemic")
        .join("settings")
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let (key, value) = (key.trim(), value.trim());
            let number = value.parse::<f32>().ok().filter(|v| v.is_finite());
            let p = &mut s.params;
            match (key, number) {
                ("source", _) => s.source = Some(value.to_string()).filter(|v| !v.is_empty()),
                ("bypass", _) => s.bypass = value == "true",
                ("theme", _) => s.theme = ThemeChoice::ALL.into_iter().find(|t| t.key() == value).unwrap_or_default(),
                ("vad", Some(v)) => p.vad_threshold = (v / 100.0).clamp(0.0, 1.0),
                ("floor", Some(v)) => p.floor_db = v.clamp(-90.0, 0.0),
                ("margin", Some(v)) => p.margin_db = v.clamp(0.0, 48.0),
                ("hold", Some(v)) => p.hold_ms = v.clamp(0.0, 800.0),
                ("attenuation", Some(v)) => p.attenuation_db = v.clamp(0.0, 80.0),
                ("recovery", Some(v)) => p.recovery_db_per_s = v.clamp(0.0, 0.8),
                _ => {}
            }
        }
        s
    }

    pub fn render(&self) -> String {
        let p = &self.params;
        format!(
            "source = {}\nbypass = {}\ntheme = {}\nvad = {}\nfloor = {}\nmargin = {}\nhold = {}\nattenuation = {}\nrecovery = {}\n",
            self.source.as_deref().unwrap_or(""),
            self.bypass,
            self.theme.key(),
            p.vad_threshold * 100.0,
            p.floor_db,
            p.margin_db,
            p.hold_ms,
            p.attenuation_db,
            p.recovery_db_per_s
        )
    }

    pub fn load() -> Self {
        fs::read_to_string(path()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, self.render())?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let s = Settings {
            source: Some("alsa_input.usb-Logitech_H390-00.mono-fallback".into()),
            params: Params { margin_db: 9.5, hold_ms: 150.0, ..Params::default() },
            bypass: true,
            theme: ThemeChoice::Light,
        };
        assert_eq!(Settings::parse(&s.render()), s);
        assert_eq!(Settings::parse(&Settings::default().render()), Settings::default());
    }

    #[test]
    fn ignores_garbage_and_clamps() {
        let s = Settings::parse("margin = 999\nfloor = nan\nhold\n# comment\nwhatever = 3\nvad = 70\ntheme = purple\n");
        assert_eq!(s.theme, ThemeChoice::Auto);
        assert_eq!(s.params.margin_db, 48.0);
        assert_eq!(s.params.floor_db, Params::default().floor_db);
        assert!((s.params.vad_threshold - 0.7).abs() < 1e-6);
    }
}
