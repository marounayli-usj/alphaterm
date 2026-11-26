//! User configuration, loaded from `~/.config/alphaterm/config.toml`.
//!
//! Every field has a default that mirrors the user's kitty setup, so the file is optional.

use std::path::PathBuf;

use serde::Deserialize;

/// Straight-alpha sRGB color with components in `0.0..=1.0`.
pub type Color = [f32; 4];

pub fn rgb(hex: u32) -> Color {
    [
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
        1.0,
    ]
}

pub fn with_alpha(mut c: Color, a: f32) -> Color {
    c[3] = a;
    c
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

fn parse_hex(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(rgb)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub sidebar: SidebarConfig,
    pub shell: ShellConfig,
    pub colors: ColorsConfig,
    pub scrollback: usize,
    /// Wgpu backend: "auto", "vulkan" or "gl".
    pub gpu_backend: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: FontConfig::default(),
            window: WindowConfig::default(),
            cursor: CursorConfig::default(),
            sidebar: SidebarConfig::default(),
            shell: ShellConfig::default(),
            colors: ColorsConfig::default(),
            scrollback: 10_000,
            gpu_backend: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    pub family: String,
    /// Size in points.
    pub size: f32,
    /// Size of tab bar, sidebar and status bar text, in points.
    pub ui_size: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { family: "JetBrainsMono Nerd Font".into(), size: 11.0, ui_size: 10.0 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub opacity: f32,
    pub blur: bool,
    /// Padding around each pane, in logical pixels.
    pub padding: f32,
    pub width: u32,
    pub height: u32,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { opacity: 0.92, blur: true, padding: 10.0, width: 1200, height: 760 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CursorConfig {
    /// "beam", "block" or "underline".
    pub shape: String,
    pub blink: bool,
    /// Stop blinking after this many seconds without input (0 = never stop).
    pub stop_blinking_after: f32,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self { shape: "beam".into(), blink: true, stop_blinking_after: 15.0 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SidebarConfig {
    pub visible: bool,
    /// Width in logical pixels.
    pub width: f32,
    pub show_hidden: bool,
    /// Program the header button opens the folder with. Falls back to the system default
    /// (`xdg-open`) when it is not installed.
    pub file_manager: String,
    /// Terminal editor for files dragged onto a pane. Empty means `$VISUAL`, `$EDITOR`, then
    /// nano or vim, whichever is installed.
    pub editor: String,
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self { visible: true, width: 250.0, show_hidden: true, file_manager: "dolphin".into(), editor: String::new() }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    /// Shell to launch. Defaults to `$SHELL`.
    pub program: Option<String>,
    /// Inject the bash integration (command blocks and cwd tracking).
    pub integration: bool,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self { program: None, integration: true }
    }
}

/// Colors as written in the config file.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ColorsConfig {
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    pub cursor_text: String,
    pub selection_background: String,
    pub selection_foreground: String,
    pub url: String,
    pub accent: String,
    /// Background of the tab bar, sidebar and status bar.
    pub chrome_background: String,
    pub chrome_highlight: String,
    pub chrome_dim: String,
    pub success: String,
    pub error: String,
    pub running: String,
    /// The 16 ANSI colors: black, red, green, yellow, blue, magenta, cyan, white, then bright.
    pub palette: Vec<String>,
}

impl Default for ColorsConfig {
    fn default() -> Self {
        // Tokyo Night (folke/tokyonight.nvim, "night" style).
        let s = |v: &str| v.to_string();
        Self {
            background: s("#1a1b26"),
            foreground: s("#c0caf5"),
            cursor: s("#c0caf5"),
            cursor_text: s("#1a1b26"),
            selection_background: s("#283457"),
            selection_foreground: s("#c0caf5"),
            url: s("#73daca"),
            accent: s("#7aa2f7"),
            chrome_background: s("#16161e"),
            chrome_highlight: s("#292e42"),
            chrome_dim: s("#565f89"),
            success: s("#9ece6a"),
            error: s("#f7768e"),
            running: s("#7aa2f7"),
            palette: [
                "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff",
                "#a9b1d6", "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7",
                "#7dcfff", "#c0caf5",
            ]
            .iter()
            .map(|v| v.to_string())
            .collect(),
        }
    }
}

/// Parsed colors used by the renderer.
#[derive(Debug, Clone)]
pub struct Theme {
    pub background: Color,
    pub foreground: Color,
    pub cursor: Color,
    pub cursor_text: Color,
    pub selection_background: Color,
    pub selection_foreground: Color,
    pub url: Color,
    pub accent: Color,
    pub chrome_background: Color,
    pub chrome_highlight: Color,
    pub chrome_dim: Color,
    pub success: Color,
    pub error: Color,
    pub running: Color,
    pub palette: [Color; 16],
}

impl Theme {
    pub fn from_config(c: &ColorsConfig) -> Theme {
        let d = ColorsConfig::default();
        let p = |v: &str, fallback: &str| parse_hex(v).or_else(|| parse_hex(fallback)).unwrap();
        let mut palette = [[0.0; 4]; 16];
        for (i, slot) in palette.iter_mut().enumerate() {
            let v = c.palette.get(i).map(String::as_str).unwrap_or(&d.palette[i]);
            *slot = p(v, &d.palette[i]);
        }
        Theme {
            background: p(&c.background, &d.background),
            foreground: p(&c.foreground, &d.foreground),
            cursor: p(&c.cursor, &d.cursor),
            cursor_text: p(&c.cursor_text, &d.cursor_text),
            selection_background: p(&c.selection_background, &d.selection_background),
            selection_foreground: p(&c.selection_foreground, &d.selection_foreground),
            url: p(&c.url, &d.url),
            accent: p(&c.accent, &d.accent),
            chrome_background: p(&c.chrome_background, &d.chrome_background),
            chrome_highlight: p(&c.chrome_highlight, &d.chrome_highlight),
            chrome_dim: p(&c.chrome_dim, &d.chrome_dim),
            success: p(&c.success, &d.success),
            error: p(&c.error, &d.error),
            running: p(&c.running, &d.running),
            palette,
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config")).join("alphaterm/config.toml")
}

pub fn load() -> Config {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                log::error!("Invalid config {}: {err}", path.display());
                Config::default()
            },
        },
        Err(_) => Config::default(),
    }
}

pub const DEFAULT_CONFIG: &str = include_str!("../config.example.toml");

/// Built-in color themes offered in the appearance panel.
pub struct Preset {
    pub name: &'static str,
    /// background, foreground, cursor, cursor_text, selection_background, selection_foreground,
    /// url, accent, chrome_background, chrome_highlight, chrome_dim, success, error, running.
    pub ui: [&'static str; 14],
    pub palette: [&'static str; 16],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Tokyo Night",
        ui: ["#1a1b26", "#c0caf5", "#c0caf5", "#1a1b26", "#283457", "#c0caf5", "#73daca", "#7aa2f7", "#16161e", "#292e42", "#565f89", "#9ece6a", "#f7768e", "#7aa2f7"],
        palette: ["#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6", "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5"],
    },
    Preset {
        name: "Tokyo Storm",
        ui: ["#24283b", "#c0caf5", "#c0caf5", "#24283b", "#2e3c64", "#c0caf5", "#73daca", "#7aa2f7", "#1f2335", "#292e42", "#565f89", "#9ece6a", "#f7768e", "#7aa2f7"],
        palette: ["#1d202f", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6", "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5"],
    },
    Preset {
        name: "Catppuccin",
        ui: ["#1e1e2e", "#cdd6f4", "#f5e0dc", "#1e1e2e", "#45475a", "#cdd6f4", "#89dceb", "#89b4fa", "#181825", "#313244", "#6c7086", "#a6e3a1", "#f38ba8", "#89b4fa"],
        palette: ["#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de", "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8"],
    },
    Preset {
        name: "Gruvbox",
        ui: ["#282828", "#ebdbb2", "#ebdbb2", "#282828", "#504945", "#ebdbb2", "#83a598", "#83a598", "#1d2021", "#3c3836", "#7c6f64", "#b8bb26", "#fb4934", "#83a598"],
        palette: ["#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984", "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2"],
    },
    Preset {
        name: "Dracula",
        ui: ["#282a36", "#f8f8f2", "#f8f8f2", "#282a36", "#44475a", "#f8f8f2", "#8be9fd", "#bd93f9", "#21222c", "#44475a", "#6272a4", "#50fa7b", "#ff5555", "#bd93f9"],
        palette: ["#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2", "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff"],
    },
    Preset {
        name: "Nord",
        ui: ["#2e3440", "#d8dee9", "#d8dee9", "#2e3440", "#434c5e", "#d8dee9", "#88c0d0", "#88c0d0", "#242933", "#3b4252", "#616e88", "#a3be8c", "#bf616a", "#81a1c1"],
        palette: ["#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0", "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4"],
    },
    Preset {
        name: "One Dark",
        ui: ["#282c34", "#abb2bf", "#528bff", "#282c34", "#3e4451", "#abb2bf", "#56b6c2", "#61afef", "#21252b", "#2c313a", "#5c6370", "#98c379", "#e06c75", "#61afef"],
        palette: ["#282c34", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf", "#5c6370", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#ffffff"],
    },
    Preset {
        name: "Rose Pine",
        ui: ["#191724", "#e0def4", "#e0def4", "#191724", "#403d52", "#e0def4", "#9ccfd8", "#c4a7e7", "#1f1d2e", "#26233a", "#6e6a86", "#9ccfd8", "#eb6f92", "#c4a7e7"],
        palette: ["#26233a", "#eb6f92", "#31748f", "#f6c177", "#9ccfd8", "#c4a7e7", "#ebbcba", "#e0def4", "#6e6a86", "#eb6f92", "#31748f", "#f6c177", "#9ccfd8", "#c4a7e7", "#ebbcba", "#e0def4"],
    },
    Preset {
        name: "Kanagawa",
        ui: ["#1f1f28", "#dcd7ba", "#c8c093", "#1f1f28", "#2d4f67", "#c8c093", "#7fb4ca", "#7e9cd8", "#16161d", "#2a2a37", "#727169", "#98bb6c", "#e82424", "#7e9cd8"],
        palette: ["#090618", "#c34043", "#76946a", "#c0a36e", "#7e9cd8", "#957fb8", "#6a9589", "#c8c093", "#727169", "#e82424", "#98bb6c", "#e6c384", "#7fb4ca", "#938aa9", "#7aa89f", "#dcd7ba"],
    },
    Preset {
        name: "Everforest",
        ui: ["#2d353b", "#d3c6aa", "#d3c6aa", "#2d353b", "#543a48", "#d3c6aa", "#83c092", "#a7c080", "#232a2e", "#3d484d", "#859289", "#a7c080", "#e67e80", "#7fbbb3"],
        palette: ["#475258", "#e67e80", "#a7c080", "#dbbc7f", "#7fbbb3", "#d699b6", "#83c092", "#d3c6aa", "#475258", "#e67e80", "#a7c080", "#dbbc7f", "#7fbbb3", "#d699b6", "#83c092", "#d3c6aa"],
    },
    Preset {
        name: "Monokai",
        ui: ["#272822", "#f8f8f2", "#f8f8f0", "#272822", "#49483e", "#f8f8f2", "#66d9ef", "#a6e22e", "#1e1f1c", "#3e3d32", "#75715e", "#a6e22e", "#f92672", "#66d9ef"],
        palette: ["#272822", "#f92672", "#a6e22e", "#f4bf75", "#66d9ef", "#ae81ff", "#a1efe4", "#f8f8f2", "#75715e", "#f92672", "#a6e22e", "#f4bf75", "#66d9ef", "#ae81ff", "#a1efe4", "#f9f8f5"],
    },
    Preset {
        name: "Ayu Dark",
        ui: ["#0b0e14", "#bfbdb6", "#e6b450", "#0b0e14", "#1f2d42", "#bfbdb6", "#39bae6", "#e6b450", "#07090d", "#1b202a", "#565b66", "#7fd962", "#d95757", "#39bae6"],
        palette: ["#1e232b", "#ea6c73", "#7fd962", "#f9af4f", "#53bdfa", "#cda1fa", "#90e1c6", "#c7c7c7", "#686868", "#f07178", "#aad94c", "#ffb454", "#59c2ff", "#d2a6ff", "#95e6cb", "#ffffff"],
    },
    Preset {
        name: "Night Owl",
        ui: ["#011627", "#d6deeb", "#80a4c2", "#011627", "#1d3b53", "#d6deeb", "#7fdbca", "#82aaff", "#010e1a", "#0b2942", "#637777", "#22da6e", "#ef5350", "#82aaff"],
        palette: ["#011627", "#ef5350", "#22da6e", "#addb67", "#82aaff", "#c792ea", "#21c7a8", "#ffffff", "#575656", "#ef5350", "#22da6e", "#ffeb95", "#82aaff", "#c792ea", "#7fdbca", "#ffffff"],
    },
    Preset {
        name: "Palenight",
        ui: ["#292d3e", "#a6accd", "#ffcc00", "#292d3e", "#444267", "#a6accd", "#89ddff", "#c792ea", "#202331", "#34324a", "#676e95", "#c3e88d", "#f07178", "#82aaff"],
        palette: ["#292d3e", "#f07178", "#c3e88d", "#ffcb6b", "#82aaff", "#c792ea", "#89ddff", "#d0d0d0", "#434758", "#ff8b92", "#ddffa7", "#ffe585", "#9cc4ff", "#e1acff", "#a3f7ff", "#ffffff"],
    },
    Preset {
        name: "GitHub Dark",
        ui: ["#0d1117", "#c9d1d9", "#58a6ff", "#0d1117", "#264f78", "#c9d1d9", "#58a6ff", "#58a6ff", "#010409", "#21262d", "#8b949e", "#3fb950", "#f85149", "#58a6ff"],
        palette: ["#484f58", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4", "#6e7681", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#f0f6fc"],
    },
    Preset {
        name: "Solarized",
        ui: ["#002b36", "#839496", "#93a1a1", "#002b36", "#073642", "#93a1a1", "#2aa198", "#268bd2", "#00212b", "#073642", "#586e75", "#859900", "#dc322f", "#268bd2"],
        palette: ["#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5", "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3"],
    },
    Preset {
        name: "Tokyo Day",
        ui: ["#e1e2e7", "#3760bf", "#3760bf", "#e1e2e7", "#b7c1e3", "#3760bf", "#387068", "#2e7de9", "#d0d5e3", "#c4c8da", "#848cb5", "#587539", "#f52a65", "#2e7de9"],
        palette: ["#e9e9ed", "#f52a65", "#587539", "#8c6c3e", "#2e7de9", "#9854f1", "#007197", "#6172b0", "#a1a6c5", "#f52a65", "#587539", "#8c6c3e", "#2e7de9", "#9854f1", "#007197", "#3760bf"],
    },
    Preset {
        name: "Latte",
        ui: ["#eff1f5", "#4c4f69", "#dc8a78", "#eff1f5", "#acb0be", "#4c4f69", "#04a5e5", "#1e66f5", "#e6e9ef", "#ccd0da", "#8c8fa1", "#40a02b", "#d20f39", "#1e66f5"],
        palette: ["#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be", "#6c6f85", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc"],
    },
    Preset {
        name: "Solarized Lt",
        ui: ["#fdf6e3", "#657b83", "#586e75", "#fdf6e3", "#eee8d5", "#586e75", "#2aa198", "#268bd2", "#eee8d5", "#e4ddc8", "#93a1a1", "#859900", "#dc322f", "#268bd2"],
        palette: ["#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5", "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3"],
    },
    Preset {
        name: "GitHub Light",
        ui: ["#ffffff", "#24292f", "#0969da", "#ffffff", "#b6e3ff", "#24292f", "#0969da", "#0969da", "#f6f8fa", "#d0d7de", "#6e7781", "#1a7f37", "#cf222e", "#0969da"],
        palette: ["#24292f", "#cf222e", "#116329", "#4d2d00", "#0969da", "#8250df", "#1b7c83", "#6e7781", "#57606a", "#a40e26", "#1a7f37", "#633c01", "#218bff", "#a475f9", "#3192aa", "#8c959f"],
    },
];

/// Accent colors offered in the appearance panel; they override the theme's accent.
pub const ACCENTS: &[&str] = &[
    "#7aa2f7", "#bb9af7", "#f5a9d0", "#f7768e", "#ff9e64", "#e0af68", "#9ece6a", "#73daca", "#7dcfff", "#a9b1d6",
];

const COLOR_KEYS: [&str; 14] = [
    "background", "foreground", "cursor", "cursor_text", "selection_background", "selection_foreground",
    "url", "accent", "chrome_background", "chrome_highlight", "chrome_dim", "success", "error", "running",
];

impl Preset {
    pub fn colors(&self) -> ColorsConfig {
        let u = |i: usize| self.ui[i].to_string();
        ColorsConfig {
            background: u(0),
            foreground: u(1),
            cursor: u(2),
            cursor_text: u(3),
            selection_background: u(4),
            selection_foreground: u(5),
            url: u(6),
            accent: u(7),
            chrome_background: u(8),
            chrome_highlight: u(9),
            chrome_dim: u(10),
            success: u(11),
            error: u(12),
            running: u(13),
            palette: self.palette.iter().map(|c| c.to_string()).collect(),
        }
    }

    /// Whether the given colors are this preset's. The accent is not compared, since it can be
    /// overridden separately.
    pub fn matches(&self, c: &ColorsConfig) -> bool {
        let eq = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b);
        eq(&c.background, self.ui[0]) && eq(&c.foreground, self.ui[1]) && eq(&c.chrome_background, self.ui[8])
    }
}

/// Write the appearance settings into the config file, keeping everything else (including
/// comments) as it is.
pub fn save_appearance(cfg: &Config) -> Result<(), String> {
    use toml_edit::{value, Array, DocumentMut, Item, Table};
    let path = config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;

    fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> &'a mut Table {
        if !doc.contains_table(name) {
            doc.insert(name, Item::Table(Table::new()));
        }
        doc[name].as_table_mut().expect("table")
    }
    let font = table(&mut doc, "font");
    font["family"] = value(cfg.font.family.clone());
    font["size"] = value(cfg.font.size as f64);
    let window = table(&mut doc, "window");
    window["opacity"] = value((cfg.window.opacity as f64 * 100.0).round() / 100.0);
    window["blur"] = value(cfg.window.blur);
    window["padding"] = value(cfg.window.padding.round() as i64);
    let cursor = table(&mut doc, "cursor");
    cursor["shape"] = value(cfg.cursor.shape.clone());
    cursor["blink"] = value(cfg.cursor.blink);
    let colors = table(&mut doc, "colors");
    let c = &cfg.colors;
    let values = [
        &c.background, &c.foreground, &c.cursor, &c.cursor_text, &c.selection_background,
        &c.selection_foreground, &c.url, &c.accent, &c.chrome_background, &c.chrome_highlight,
        &c.chrome_dim, &c.success, &c.error, &c.running,
    ];
    for (key, v) in COLOR_KEYS.iter().zip(values) {
        colors[*key] = value(v.clone());
    }
    let mut palette = Array::new();
    for v in &c.palette {
        palette.push(v.clone());
    }
    colors["palette"] = value(palette);

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())
}

/// Monospace font families installed on the system, the preferred ones first.
pub fn monospace_families(current: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        // No fontconfig: offer the common coding fonts DirectWrite can find.
        use crossfont::{FontDesc, Rasterize, Rasterizer, Size, Slant, Style, Weight};
        let candidates = [
            current, "Cascadia Mono", "Cascadia Code", "JetBrainsMono Nerd Font", "JetBrains Mono",
            "Fira Code", "Hack", "Consolas", "Lucida Console", "Courier New",
        ];
        let Ok(mut rasterizer) = Rasterizer::new() else { return vec![current.to_string()] };
        let mut names: Vec<String> = Vec::new();
        for name in candidates {
            let desc = FontDesc::new(name, Style::Description { slant: Slant::Normal, weight: Weight::Normal });
            if !names.iter().any(|n| n == name) && rasterizer.load_font(&desc, Size::new(11.0)).is_ok() {
                names.push(name.to_string());
            }
        }
        if names.is_empty() {
            names.push(current.to_string());
        }
        names.truncate(6);
        return names;
    }
    #[allow(unreachable_code)]
    let families = |args: &[&str]| -> Vec<String> {
        match std::process::Command::new("fc-list").args(args).output() {
            Ok(out) => String::from_utf8_lossy(&out.stdout)
                .lines()
                .flat_map(|l| l.split(',').map(|n| n.trim().to_string()).collect::<Vec<_>>())
                .filter(|n| !n.is_empty())
                .collect(),
            Err(_) => Vec::new(),
        }
    };
    // Monospace families, plus Nerd Fonts, which fontconfig does not always flag as monospace.
    let mut names: Vec<String> = families(&[":spacing=mono", "family"])
        .into_iter()
        .chain(families(&[":", "family"]).into_iter().filter(|n| n.ends_with("Nerd Font")))
        .collect();
    names.sort();
    names.dedup();
    // Drop emoji fonts, weight-specific names and the "Mono"/"Propo"/no-ligature twins of Nerd
    // Fonts, which look the same here since ligatures are not rendered.
    names.retain(|n| {
        let twin = n.ends_with("Nerd Font Mono") || n.ends_with("Nerd Font Propo") || n.contains("MonoNL");
        let short = n.contains(" NF") || n.ends_with(" NFM") || n.ends_with(" NFP");
        // Fontconfig marks some symbol fonts as monospace; keep names that look like coding fonts.
        let coding = ["Mono", "Nerd Font", "Code", "Hack", "Iosevka", "Courier", "Consol", "Inconsolata", "Cascadia", "Menlo"]
            .iter()
            .any(|k| n.contains(k));
        coding && !twin && !short && !n.contains("Emoji") && !n.starts_with("FreeMono")
    });
    let rank = |n: &String| (n != current, !n.contains("Nerd Font"), n.to_lowercase());
    names.sort_by_key(rank);
    if !names.iter().any(|n| n == current) {
        names.insert(0, current.to_string());
    }
    names.truncate(6);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_and_match() {
        for preset in PRESETS {
            let colors = preset.colors();
            let theme = Theme::from_config(&colors);
            assert_eq!(theme.background, parse_hex(preset.ui[0]).unwrap(), "{}", preset.name);
            assert!(preset.matches(&colors));
        }
        assert!(PRESETS[0].matches(&ColorsConfig::default()));
    }
}
