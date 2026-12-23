//! The Evo app's colours in a terminal (FR-23).
//!
//! The values are those of the app: `apps/desktop/src/index.css` and the
//! palette of its Terminal, `terminal-theme.ts`. As in `DESIGN.md`, almost
//! everything is grey, the accent marks what can be acted on, and the status
//! colours are for small marks and changed lines. The app keeps its choice of
//! theme in its window, out of reach here, so `evo` has its own (`/theme`).

use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use serde_json::json;

use crate::prefs;

/// `0xRRGGBB`.
pub type Color = u32;

pub struct Palette {
    /// Text on `surface`.
    pub text: Color,
    pub accent: Color,
    /// Secondary text.
    pub muted: Color,
    /// Hairlines.
    pub border: Color,
    /// Behind the person's messages and inline code.
    pub surface: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
    pub keyword: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub function: Color,
}

pub const DARK: Palette = Palette {
    text: 0xededed,
    accent: 0x3291ff,
    muted: 0x999999,
    border: 0x474747,
    surface: 0x292929,
    good: 0x62c073,
    warn: 0xffb224,
    bad: 0xff6369,
    keyword: 0xf472b6,
    string: 0x62c073,
    number: 0x52a8ff,
    comment: 0x707070,
    function: 0xbf7af0,
};

pub const LIGHT: Palette = Palette {
    text: 0x171717,
    accent: 0x0072f5,
    muted: 0x666666,
    border: 0xc7c7c7,
    surface: 0xf2f2f2,
    good: 0x297a3a,
    warn: 0xa35200,
    bad: 0xd93036,
    keyword: 0xc2185b,
    string: 0x297a3a,
    number: 0x0068d6,
    comment: 0x8f8f8f,
    function: 0x7d00cc,
};

pub const NAMES: [&str; 3] = ["auto", "dark", "light"];

static CHOICE: AtomicU8 = AtomicU8::new(0);

pub fn now() -> &'static Palette {
    match CHOICE.load(Ordering::Relaxed) {
        1 => &DARK,
        2 => &LIGHT,
        _ if light_terminal(std::env::var("COLORFGBG").ok().as_deref()) => &LIGHT,
        _ => &DARK,
    }
}

/// `15;0`: many terminals tell their colours, background last.
fn light_terminal(told: Option<&str>) -> bool {
    let background = told.and_then(|told| told.rsplit(';').next()?.parse::<u8>().ok());
    matches!(background, Some(7 | 9..=15))
}

pub fn choose(name: &str) -> bool {
    let at = NAMES.iter().position(|known| *known == name);
    if let Some(at) = at {
        CHOICE.store(at as u8, Ordering::Relaxed);
    }
    at.is_some()
}

pub fn chosen() -> &'static str {
    NAMES[usize::from(CHOICE.load(Ordering::Relaxed)).min(2)]
}

/// Use `EVO_THEME`, or what `/theme` saved.
pub fn load(agent_dir: &Path) {
    let saved = || {
        let saved = prefs::get(agent_dir, "theme").ok()?;
        saved.as_str().map(str::to_string)
    };
    if let Some(name) = std::env::var("EVO_THEME").ok().or_else(saved) {
        choose(&name);
    }
}

pub fn save(agent_dir: &Path) -> Result<(), String> {
    prefs::set(agent_dir, "theme", json!(chosen()))
}

fn all_colors() -> bool {
    static ALL: OnceLock<bool> = OnceLock::new();
    *ALL.get_or_init(|| {
        let told = std::env::var("COLORTERM").unwrap_or_default();
        // Every console of Windows 10 and later has them, and says nothing.
        cfg!(windows) || told.contains("truecolor") || told.contains("24bit")
    })
}

/// The terminal's code for text in `color`.
pub fn text(color: Color) -> String {
    code(38, color, all_colors())
}

/// The code for `color` behind text.
pub fn behind(color: Color) -> String {
    code(48, color, all_colors())
}

fn code(what: u8, color: Color, all: bool) -> String {
    let [_, r, g, b] = color.to_be_bytes();
    if all {
        return format!("{what};2;{r};{g};{b}");
    }
    let near = if r == g && g == b {
        // 24 greys from 8 to 238.
        232 + (u16::from(r.saturating_sub(3)) / 10).min(23)
    } else {
        let step = |v: u8| {
            if v < 48 {
                0
            } else {
                u16::from(v.saturating_sub(35)) / 40
            }
        };
        16 + 36 * step(r) + 6 * step(g) + step(b)
    };
    format!("{what};5;{near}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change of the app's colours must be made here too.
    #[test]
    fn the_colours_are_the_apps() {
        let css = include_str!("../../../apps/desktop/src/index.css");
        let terminal =
            include_str!("../../../apps/desktop/src/features/terminal/terminal-theme.ts");
        let (light, dark) = css.split_once("\n.dark {").unwrap();
        let (dark_ansi, light_ansi) = terminal.split_once("const ANSI_LIGHT").unwrap();
        for (palette, css, ansi) in [(DARK, dark, dark_ansi), (LIGHT, light, light_ansi)] {
            let has = |text: &str, name: &str, color: Color| {
                let line = text
                    .lines()
                    .find(|line| line.trim_start().starts_with(name));
                let color = format!("#{color:06x}");
                assert!(line.unwrap_or_default().contains(&color), "{name} {color}");
            };
            has(css, "--foreground:", palette.text);
            has(css, "--brand:", palette.accent);
            has(css, "--muted-foreground:", palette.muted);
            has(css, "--muted:", palette.surface);
            has(css, "--chart-4:", palette.border);
            has(css, "--syn-keyword:", palette.keyword);
            has(css, "--syn-string:", palette.string);
            has(css, "--syn-number:", palette.number);
            has(css, "--syn-comment:", palette.comment);
            has(css, "--syn-function:", palette.function);
            has(ansi, "red:", palette.bad);
            has(ansi, "green:", palette.good);
            has(ansi, "yellow:", palette.warn);
        }
    }

    #[test]
    fn older_terminals_get_a_near_colour() {
        assert_eq!(code(38, 0x3291ff, true), "38;2;50;145;255");
        assert_eq!(code(38, 0x3291ff, false), "38;5;33");
        assert_eq!(code(48, 0x292929, false), "48;5;235");
    }

    #[test]
    fn a_light_terminal_is_known_by_what_it_says() {
        assert!(light_terminal(Some("0;15")) && light_terminal(Some("0;default;7")));
        assert!(!light_terminal(Some("15;0")) && !light_terminal(None));
    }
}
