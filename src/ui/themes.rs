//! Built-in Neo Yard color themes (4 dark + 4 light).
//!
//! Original palettes designed around glare-free reading, distinct warmth/hue
//! personalities, and synchronized UI + terminal + editor/diff syntax tokens.
//! Dark and light choices are stored independently so `ThemePref::Auto` pairs
//! your preferred dark and light themes seamlessly when Windows switches modes.

use nsh_core::prelude::set_tokens;
use serde_json::{Value as JsonValue, json};

use crate::state::types::AppearanceMode;

pub const DEFAULT_DARK_THEME: &str = "yard-night";
pub const DEFAULT_LIGHT_THEME: &str = "yard-day";

#[derive(Debug, Clone, Copy)]
pub struct SyntaxPalette {
    pub comment: &'static str,
    pub keyword: &'static str,
    pub string: &'static str,
    pub number: &'static str,
    pub title: &'static str,
    pub attribute: &'static str,
    pub type_name: &'static str,
    pub operator: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct ThemeSpec {
    pub id: &'static str,
    pub name_key: &'static str,
    pub dark: bool,
    // Core surfaces
    pub background: &'static str,
    pub foreground: &'static str,
    pub card: &'static str,
    pub popover: &'static str,
    pub primary: &'static str,
    pub primary_foreground: &'static str,
    pub secondary: &'static str,
    pub muted: &'static str,
    pub muted_foreground: &'static str,
    pub destructive: &'static str,
    pub border: &'static str,
    pub input: &'static str,
    // Chrome & workspace layers
    pub chrome: &'static str,
    pub sidebar: &'static str,
    pub pane: &'static str,
    pub pane_inactive: &'static str,
    pub panel: &'static str,
    pub panel_border: &'static str,
    // Glass tokens
    pub glass_rim: &'static str,
    pub glass_highlight: &'static str,
    pub glass_hover: &'static str,
    pub glass_pressed: &'static str,
    // Text hierarchy
    pub fg_secondary: &'static str,
    pub fg_muted: &'static str,
    pub fg_dim: &'static str,
    // Status & Git semantics
    pub status_working: &'static str,
    pub status_blocked: &'static str,
    pub status_done: &'static str,
    pub status_idle: &'static str,
    pub status_error: &'static str,
    pub term_green: &'static str,
    pub term_cyan: &'static str,
    pub term_yellow: &'static str,
    pub term_magenta: &'static str,
    pub term_blue: &'static str,
    pub term_red: &'static str,
    pub git_add: &'static str,
    pub git_mod: &'static str,
    pub git_del: &'static str,
    pub scrim: &'static str,
    pub selection_row: &'static str,
    // Terminal colors
    pub term_cursor_text: &'static str,
    pub term_selection: &'static str,
    pub ansi: [&'static str; 16],
    // Editor & DiffView syntax highlighting
    pub syntax: SyntaxPalette,
}

impl ThemeSpec {
    pub fn token_hex(&self, name: &str) -> &'static str {
        match name {
            "background" => self.pane,
            "foreground" | "card-foreground" | "popover-foreground" | "secondary-foreground" => {
                self.foreground
            }
            "card" => self.card,
            "popover" => self.popover,
            "primary" | "accent" | "ring" => self.primary,
            "primary-foreground" | "accent-foreground" => self.primary_foreground,
            "secondary" => self.secondary,
            "muted" => self.muted,
            "muted-foreground" => self.muted_foreground,
            "destructive" => self.destructive,
            "border" => self.border,
            "input" => self.input,
            "chrome" => self.chrome,
            "sidebar" => self.sidebar,
            "pane" => self.pane,
            "pane-inactive" => self.pane_inactive,
            "panel" => self.panel,
            "panel-border" => self.panel_border,
            "glass-rim" => self.glass_rim,
            "glass-highlight" => self.glass_highlight,
            "glass-hover" => self.glass_hover,
            "glass-pressed" => self.glass_pressed,
            "fg-secondary" => self.fg_secondary,
            "fg-muted" => self.fg_muted,
            "fg-dim" => self.fg_dim,
            "caption-close" => "#c42b1c",
            "danger-foreground" => "#ffffff",
            "status-working" => self.status_working,
            "status-blocked" => self.status_blocked,
            "status-done" => self.status_done,
            "status-idle" => self.status_idle,
            "status-error" => self.status_error,
            "term-green" => self.term_green,
            "term-cyan" => self.term_cyan,
            "term-yellow" => self.term_yellow,
            "term-magenta" => self.term_magenta,
            "term-blue" => self.term_blue,
            "term-red" => self.term_red,
            "git-add" => self.git_add,
            "git-mod" => self.git_mod,
            "git-del" => self.git_del,
            "scrim" => self.scrim,
            "selection-row" => self.selection_row,
            "selection" => self.term_selection,
            _ => self.foreground,
        }
    }

    pub fn css_vars_json(&self) -> JsonValue {
        let mut map = serde_json::Map::new();
        for (k, v) in [
            ("background", self.pane),
            ("foreground", self.foreground),
            ("card", self.card),
            ("card-foreground", self.foreground),
            ("popover", self.popover),
            ("popover-foreground", self.foreground),
            ("primary", self.primary),
            ("primary-foreground", self.primary_foreground),
            ("secondary", self.secondary),
            ("secondary-foreground", self.foreground),
            ("muted", self.muted),
            ("muted-foreground", self.muted_foreground),
            ("accent", self.primary),
            ("accent-foreground", self.primary_foreground),
            ("destructive", self.destructive),
            ("border", self.border),
            ("input", self.input),
            ("ring", self.primary),
            ("chrome", self.chrome),
            ("sidebar", self.sidebar),
            ("pane", self.pane),
            ("pane-inactive", self.pane_inactive),
            ("panel", self.panel),
            ("panel-border", self.panel_border),
            ("glass-rim", self.glass_rim),
            ("glass-highlight", self.glass_highlight),
            ("glass-hover", self.glass_hover),
            ("glass-pressed", self.glass_pressed),
            ("fg-secondary", self.fg_secondary),
            ("fg-muted", self.fg_muted),
            ("fg-dim", self.fg_dim),
            ("caption-close", "#c42b1c"),
            ("danger-foreground", "#ffffff"),
            ("status-working", self.status_working),
            ("status-blocked", self.status_blocked),
            ("status-done", self.status_done),
            ("status-idle", self.status_idle),
            ("status-error", self.status_error),
            ("term-green", self.term_green),
            ("term-cyan", self.term_cyan),
            ("term-yellow", self.term_yellow),
            ("term-magenta", self.term_magenta),
            ("term-blue", self.term_blue),
            ("term-red", self.term_red),
            ("git-add", self.git_add),
            ("git-mod", self.git_mod),
            ("git-del", self.git_del),
            ("scrim", self.scrim),
            ("selection-row", self.selection_row),
            ("selection", self.term_selection),
        ] {
            map.insert(k.to_owned(), JsonValue::String(v.to_owned()));
        }
        map.insert(
            "syntax".to_owned(),
            json!({
                "comment": { "color": self.syntax.comment, "font_style": "italic" },
                "keyword": { "color": self.syntax.keyword },
                "string": { "color": self.syntax.string },
                "number": { "color": self.syntax.number },
                "title": { "color": self.syntax.title },
                "attribute": { "color": self.syntax.attribute },
                "type": { "color": self.syntax.type_name },
                "operator": { "color": self.syntax.operator }
            }),
        );
        JsonValue::Object(map)
    }

    pub fn terminal_json(&self) -> JsonValue {
        json!({
            "foreground": self.foreground,
            "background": self.pane,
            "cursor": self.primary,
            "cursorText": self.term_cursor_text,
            "selectionBackground": self.term_selection,
            "ansi": self.ansi,
        })
    }
}

pub const YARD_NIGHT: ThemeSpec = ThemeSpec {
    id: "yard-night",
    name_key: "theme.yardNight",
    dark: true,
    background: "#0d1118",
    foreground: "#e4eaf2",
    card: "#141923",
    popover: "#181d28",
    primary: "#4d9bff",
    primary_foreground: "#08121f",
    secondary: "#202736",
    muted: "#191f2c",
    muted_foreground: "#7d899d",
    destructive: "#f26b6b",
    border: "#283142",
    input: "#212838",
    chrome: "#0d1118",
    sidebar: "#131822",
    pane: "#10151e",
    pane_inactive: "#0d1119",
    panel: "#151a24",
    panel_border: "#2a3344",
    glass_rim: "#ffffff1f",
    glass_highlight: "#ffffff3d",
    glass_hover: "#ffffff0f",
    glass_pressed: "#ffffff1a",
    fg_secondary: "#a8b3c5",
    fg_muted: "#7d899d",
    fg_dim: "#586376",
    status_working: "#4d9bff",
    status_blocked: "#f0a43b",
    status_done: "#34c772",
    status_idle: "#6e7b8f",
    status_error: "#f26b6b",
    term_green: "#56d376",
    term_cyan: "#54d0da",
    term_yellow: "#e5b654",
    term_magenta: "#c8a2ff",
    term_blue: "#73b7ff",
    term_red: "#ff8c85",
    git_add: "#48c074",
    git_mod: "#d9a13b",
    git_del: "#f06464",
    scrim: "#00000059",
    selection_row: "#24579a",
    term_cursor_text: "#10151e",
    term_selection: "#24456f",
    ansi: [
        "#38404d", "#ff6166", "#2cc96b", "#e3a53a",
        "#4d9bff", "#ba8bff", "#34cbd6", "#b6c0ce",
        "#687385", "#ff898d", "#5dde8e", "#f2c166",
        "#78b6ff", "#d1b0ff", "#64dde6", "#e8eef6",
    ],
    syntax: SyntaxPalette {
        comment: "#748096",
        keyword: "#ff8f70",
        string: "#7ad39c",
        number: "#f2b96d",
        title: "#75b6ff",
        attribute: "#e8c574",
        type_name: "#5fd1cc",
        operator: "#d3a1ff",
    },
};

pub const YARD_SLATE: ThemeSpec = ThemeSpec {
    id: "yard-slate",
    name_key: "theme.yardSlate",
    dark: true,
    background: "#1c2027",
    foreground: "#d6dce6",
    card: "#262c36",
    popover: "#2c323e",
    primary: "#6ea8f4",
    primary_foreground: "#0f1622",
    secondary: "#313847",
    muted: "#282e3a",
    muted_foreground: "#8893a5",
    destructive: "#e87d7d",
    border: "#394150",
    input: "#2f3644",
    chrome: "#1c2027",
    sidebar: "#21262f",
    pane: "#242933",
    pane_inactive: "#1f242d",
    panel: "#282e39",
    panel_border: "#3a4252",
    glass_rim: "#ffffff1c",
    glass_highlight: "#ffffff36",
    glass_hover: "#ffffff0e",
    glass_pressed: "#ffffff18",
    fg_secondary: "#a9b2c1",
    fg_muted: "#8893a5",
    fg_dim: "#687385",
    status_working: "#6ea8f4",
    status_blocked: "#e2b667",
    status_done: "#6bc49c",
    status_idle: "#7e8899",
    status_error: "#e87d7d",
    term_green: "#83c499",
    term_cyan: "#73d0c9",
    term_yellow: "#dfbc7c",
    term_magenta: "#c79ee0",
    term_blue: "#7db8f5",
    term_red: "#e88282",
    git_add: "#6bc49c",
    git_mod: "#e2b667",
    git_del: "#e87d7d",
    scrim: "#0a0d1266",
    selection_row: "#355075",
    term_cursor_text: "#1c2027",
    term_selection: "#354b69",
    ansi: [
        "#383f4b", "#e87d7d", "#83c499", "#dfbc7c",
        "#6ea8f4", "#c79ee0", "#73d0c9", "#c8cfdb",
        "#717b8c", "#f29d9d", "#a1d6b2", "#ecd09b",
        "#94c2f8", "#dabae8", "#94dfd9", "#e6eaf0",
    ],
    syntax: SyntaxPalette {
        comment: "#8590a2",
        keyword: "#df9872",
        string: "#83c499",
        number: "#dfbc7c",
        title: "#7db8f5",
        attribute: "#e5a6b5",
        type_name: "#73d0c9",
        operator: "#c79ee0",
    },
};

pub const YARD_EMBER: ThemeSpec = ThemeSpec {
    id: "yard-ember",
    name_key: "theme.yardEmber",
    dark: true,
    background: "#1a1613",
    foreground: "#e7ddd1",
    card: "#26211c",
    popover: "#2d2721",
    primary: "#e4a44f",
    primary_foreground: "#1c140a",
    secondary: "#342d26",
    muted: "#29241f",
    muted_foreground: "#9c8c7c",
    destructive: "#e87a6a",
    border: "#3b332b",
    input: "#302923",
    chrome: "#1a1613",
    sidebar: "#211c18",
    pane: "#231f1b",
    pane_inactive: "#1e1a16",
    panel: "#28231e",
    panel_border: "#3d352e",
    glass_rim: "#fff3e01f",
    glass_highlight: "#fff3e038",
    glass_hover: "#fff3e010",
    glass_pressed: "#fff3e01a",
    fg_secondary: "#baa897",
    fg_muted: "#9c8c7c",
    fg_dim: "#726458",
    status_working: "#e4a44f",
    status_blocked: "#f0c05a",
    status_done: "#7ec088",
    status_idle: "#8c7d70",
    status_error: "#e87a6a",
    term_green: "#97c47a",
    term_cyan: "#76b9b0",
    term_yellow: "#ebc068",
    term_magenta: "#c894d4",
    term_blue: "#7ab8c9",
    term_red: "#e87a6a",
    git_add: "#7ec088",
    git_mod: "#e4a44f",
    git_del: "#e87a6a",
    scrim: "#0e0a0766",
    selection_row: "#523e28",
    term_cursor_text: "#1c140a",
    term_selection: "#4d3c2b",
    ansi: [
        "#3c342d", "#e87a6a", "#97c47a", "#ebc068",
        "#7ab8c9", "#c894d4", "#76b9b0", "#d4c8ba",
        "#7c6d60", "#f29a8c", "#b1d698", "#f4d38a",
        "#9cd0de", "#dcb2e4", "#98d0c8", "#f0e8de",
    ],
    syntax: SyntaxPalette {
        comment: "#948577",
        keyword: "#eb8c5e",
        string: "#97c47a",
        number: "#ebc068",
        title: "#7ab8c9",
        attribute: "#e0b088",
        type_name: "#c894d4",
        operator: "#e4a44f",
    },
};

pub const YARD_TWILIGHT: ThemeSpec = ThemeSpec {
    id: "yard-twilight",
    name_key: "theme.yardTwilight",
    dark: true,
    background: "#14131c",
    foreground: "#e2dff2",
    card: "#1f1e2b",
    popover: "#252434",
    primary: "#9a8cf5",
    primary_foreground: "#120f24",
    secondary: "#2c2a3f",
    muted: "#222030",
    muted_foreground: "#8f8aa9",
    destructive: "#f07e94",
    border: "#343248",
    input: "#29273a",
    chrome: "#14131c",
    sidebar: "#1a1925",
    pane: "#1b1a26",
    pane_inactive: "#171620",
    panel: "#21202e",
    panel_border: "#36344b",
    glass_rim: "#ece8ff1f",
    glass_highlight: "#ece8ff3a",
    glass_hover: "#ece8ff10",
    glass_pressed: "#ece8ff1a",
    fg_secondary: "#b0abc9",
    fg_muted: "#8f8aa9",
    fg_dim: "#67627e",
    status_working: "#9a8cf5",
    status_blocked: "#ebb964",
    status_done: "#6bc99f",
    status_idle: "#7e7996",
    status_error: "#f07e94",
    term_green: "#7bd1a8",
    term_cyan: "#72d6d6",
    term_yellow: "#f0be7a",
    term_magenta: "#c69bf5",
    term_blue: "#82b8ff",
    term_red: "#f07e94",
    git_add: "#6bc99f",
    git_mod: "#ebb964",
    git_del: "#f07e94",
    scrim: "#09081266",
    selection_row: "#3d3566",
    term_cursor_text: "#120f24",
    term_selection: "#39335c",
    ansi: [
        "#36344a", "#f07e94", "#7bd1a8", "#f0be7a",
        "#82b8ff", "#b897ff", "#72d6d6", "#cbc6e0",
        "#716c8c", "#f7a1b1", "#9ae0be", "#f7d19b",
        "#a3ccff", "#cfb6ff", "#97e5e5", "#ece9f7",
    ],
    syntax: SyntaxPalette {
        comment: "#8781a3",
        keyword: "#b897ff",
        string: "#7bd1a8",
        number: "#f0be7a",
        title: "#82b8ff",
        attribute: "#f29fb5",
        type_name: "#72d6d6",
        operator: "#d49ef0",
    },
};

pub const YARD_DAY: ThemeSpec = ThemeSpec {
    id: "yard-day",
    name_key: "theme.yardDay",
    dark: false,
    background: "#e9eef5",
    foreground: "#1a202c",
    card: "#ffffff",
    popover: "#fafcff",
    primary: "#0b66d4",
    primary_foreground: "#ffffff",
    secondary: "#e4eaf3",
    muted: "#e9eef6",
    muted_foreground: "#596578",
    destructive: "#c62835",
    border: "#d2dae6",
    input: "#dfe5ef",
    chrome: "#e9eef5",
    sidebar: "#eff3f9",
    pane: "#fcfdff",
    pane_inactive: "#f5f8fc",
    panel: "#fafcff",
    panel_border: "#cfd8e6",
    glass_rim: "#00000017",
    glass_highlight: "#ffffffcc",
    glass_hover: "#0f172a0d",
    glass_pressed: "#0f172a17",
    fg_secondary: "#475366",
    fg_muted: "#596578",
    fg_dim: "#8b96a8",
    status_working: "#0b66d4",
    status_blocked: "#a86200",
    status_done: "#15783c",
    status_idle: "#7c899c",
    status_error: "#c62835",
    term_green: "#167b3c",
    term_cyan: "#0b727a",
    term_yellow: "#9a6200",
    term_magenta: "#7e44c9",
    term_blue: "#0b66d4",
    term_red: "#c62835",
    git_add: "#167b3c",
    git_mod: "#9e6200",
    git_del: "#c62835",
    scrim: "#0f172a2e",
    selection_row: "#cfe2fb",
    term_cursor_text: "#ffffff",
    term_selection: "#c5dcf8",
    ansi: [
        "#232936", "#c62835", "#167b3c", "#9a6200",
        "#0b66d4", "#7e44c9", "#0b727a", "#5f6b7d",
        "#4d586b", "#a61e2a", "#1f944b", "#b57400",
        "#1f7ce8", "#945de0", "#128791", "#8a94a6",
    ],
    syntax: SyntaxPalette {
        comment: "#5d687a",
        keyword: "#8e2dc4",
        string: "#156930",
        number: "#9a4100",
        title: "#0952b3",
        attribute: "#7d4a08",
        type_name: "#0b6a7a",
        operator: "#8e2dc4",
    },
};

pub const YARD_PAPER: ThemeSpec = ThemeSpec {
    id: "yard-paper",
    name_key: "theme.yardPaper",
    dark: false,
    background: "#e8e2d7",
    foreground: "#2c261f",
    card: "#fcf9f3",
    popover: "#fbf8f2",
    primary: "#275ea3",
    primary_foreground: "#ffffff",
    secondary: "#e6dfd3",
    muted: "#ebe5d9",
    muted_foreground: "#655c51",
    destructive: "#b5322e",
    border: "#d5cec1",
    input: "#e4ddd0",
    chrome: "#e8e2d7",
    sidebar: "#efebe2",
    pane: "#f8f4ec",
    pane_inactive: "#f1ece2",
    panel: "#fbf8f2",
    panel_border: "#d5cec1",
    glass_rim: "#2c261f1a",
    glass_highlight: "#fffdf7cc",
    glass_hover: "#2c261f0d",
    glass_pressed: "#2c261f18",
    fg_secondary: "#574f45",
    fg_muted: "#655c51",
    fg_dim: "#93897c",
    status_working: "#275ea3",
    status_blocked: "#995c00",
    status_done: "#256e40",
    status_idle: "#857b6e",
    status_error: "#b5322e",
    term_green: "#256e40",
    term_cyan: "#165e6d",
    term_yellow: "#915800",
    term_magenta: "#733ea1",
    term_blue: "#275ea3",
    term_red: "#b5322e",
    git_add: "#256e40",
    git_mod: "#995c00",
    git_del: "#b5322e",
    scrim: "#241e1633",
    selection_row: "#d4dfed",
    term_cursor_text: "#ffffff",
    term_selection: "#d2dfee",
    ansi: [
        "#2c261f", "#b5322e", "#256e40", "#915800",
        "#275ea3", "#733ea1", "#165e6d", "#665d52",
        "#544c42", "#9a2623", "#2f854f", "#ad6a00",
        "#3470bd", "#8952b8", "#1d7485", "#968c7f",
    ],
    syntax: SyntaxPalette {
        comment: "#685f54",
        keyword: "#99302a",
        string: "#22612b",
        number: "#6c3b9c",
        title: "#1d549c",
        attribute: "#7d4e0b",
        type_name: "#165e6d",
        operator: "#99302a",
    },
};

pub const YARD_SAGE: ThemeSpec = ThemeSpec {
    id: "yard-sage",
    name_key: "theme.yardSage",
    dark: false,
    background: "#e1eae6",
    foreground: "#1c2925",
    card: "#f9fcfb",
    popover: "#f7fbf9",
    primary: "#136f68",
    primary_foreground: "#ffffff",
    secondary: "#dce7e2",
    muted: "#e2ece8",
    muted_foreground: "#4e645d",
    destructive: "#b8323e",
    border: "#c8d6d0",
    input: "#d9e4df",
    chrome: "#e1eae6",
    sidebar: "#e8f0ed",
    pane: "#f4f9f7",
    pane_inactive: "#ecf3f0",
    panel: "#f7fbf9",
    panel_border: "#c6d5cf",
    glass_rim: "#1329251a",
    glass_highlight: "#f7fffdcc",
    glass_hover: "#1329250d",
    glass_pressed: "#13292518",
    fg_secondary: "#41544e",
    fg_muted: "#4e645d",
    fg_dim: "#81968f",
    status_working: "#136f68",
    status_blocked: "#9b5f08",
    status_done: "#1d7540",
    status_idle: "#758982",
    status_error: "#b8323e",
    term_green: "#1d7540",
    term_cyan: "#0f6e6a",
    term_yellow: "#945b06",
    term_magenta: "#6a3994",
    term_blue: "#135b8a",
    term_red: "#b8323e",
    git_add: "#1d7540",
    git_mod: "#9b5f08",
    git_del: "#b8323e",
    scrim: "#12211c33",
    selection_row: "#c5e2de",
    term_cursor_text: "#ffffff",
    term_selection: "#c5e2de",
    ansi: [
        "#1c2925", "#b8323e", "#1d7540", "#945b06",
        "#135b8a", "#6a3994", "#0f6e6a", "#566b64",
        "#465952", "#992530", "#268c4e", "#b06d09",
        "#1c70a6", "#8049ad", "#168782", "#83968f",
    ],
    syntax: SyntaxPalette {
        comment: "#536962",
        keyword: "#135b8a",
        string: "#1d6b38",
        number: "#8f3f1d",
        title: "#0f645e",
        attribute: "#6d4c14",
        type_name: "#6a3994",
        operator: "#135b8a",
    },
};

pub const YARD_BLOSSOM: ThemeSpec = ThemeSpec {
    id: "yard-blossom",
    name_key: "theme.yardBlossom",
    dark: false,
    background: "#ece6ed",
    foreground: "#2a212e",
    card: "#ffffff",
    popover: "#fdfbfd",
    primary: "#7a49a6",
    primary_foreground: "#ffffff",
    secondary: "#e8e0ea",
    muted: "#eee7f0",
    muted_foreground: "#64556a",
    destructive: "#b82d4d",
    border: "#d8ceda",
    input: "#e5dde7",
    chrome: "#ece6ed",
    sidebar: "#f2edf3",
    pane: "#fcf9fc",
    pane_inactive: "#f5f0f6",
    panel: "#fdfbfd",
    panel_border: "#d7cdd9",
    glass_rim: "#2a212e1a",
    glass_highlight: "#fffaffcc",
    glass_hover: "#2a212e0d",
    glass_pressed: "#2a212e18",
    fg_secondary: "#56485c",
    fg_muted: "#64556a",
    fg_dim: "#94859b",
    status_working: "#7a49a6",
    status_blocked: "#9e5b12",
    status_done: "#1e734c",
    status_idle: "#86778d",
    status_error: "#b82d4d",
    term_green: "#1e734c",
    term_cyan: "#14667a",
    term_yellow: "#94550f",
    term_magenta: "#9e2561",
    term_blue: "#3e4fb3",
    term_red: "#b82d4d",
    git_add: "#1e734c",
    git_mod: "#9e5b12",
    git_del: "#b82d4d",
    scrim: "#21162630",
    selection_row: "#e1d3ee",
    term_cursor_text: "#ffffff",
    term_selection: "#e1d3ee",
    ansi: [
        "#2a212e", "#b82d4d", "#1e734c", "#94550f",
        "#3e4fb3", "#9e2561", "#14667a", "#66576c",
        "#524457", "#99213c", "#278a5d", "#b06614",
        "#4e60cc", "#ba3074", "#1b7c94", "#94849a",
    ],
    syntax: SyntaxPalette {
        comment: "#685870",
        keyword: "#9e2561",
        string: "#206640",
        number: "#8a440f",
        title: "#3e4fb3",
        attribute: "#7a3f94",
        type_name: "#14667a",
        operator: "#9e2561",
    },
};

pub const DARK_THEMES: [&'static ThemeSpec; 4] = [
    &YARD_NIGHT,
    &YARD_SLATE,
    &YARD_EMBER,
    &YARD_TWILIGHT,
];

pub const LIGHT_THEMES: [&'static ThemeSpec; 4] = [
    &YARD_DAY,
    &YARD_PAPER,
    &YARD_SAGE,
    &YARD_BLOSSOM,
];

pub fn all_themes_for(dark: bool) -> &'static [&'static ThemeSpec; 4] {
    if dark { &DARK_THEMES } else { &LIGHT_THEMES }
}

pub fn all_themes() -> impl Iterator<Item = &'static ThemeSpec> {
    DARK_THEMES.into_iter().chain(LIGHT_THEMES)
}

pub fn theme_by_id(id: &str) -> Option<&'static ThemeSpec> {
    all_themes().find(|t| t.id == id)
}

pub fn default_theme_for(app: AppearanceMode) -> &'static ThemeSpec {
    match app {
        AppearanceMode::Dark => &YARD_NIGHT,
        AppearanceMode::Light => &YARD_DAY,
    }
}

pub fn resolve_theme(dark: bool, id: &str) -> &'static ThemeSpec {
    theme_by_id(id)
        .filter(|t| t.dark == dark)
        .unwrap_or(if dark { &YARD_NIGHT } else { &YARD_DAY })
}

pub fn active_theme(app: AppearanceMode, dark_id: &str, light_id: &str) -> &'static ThemeSpec {
    match app {
        AppearanceMode::Dark => resolve_theme(true, dark_id),
        AppearanceMode::Light => resolve_theme(false, light_id),
    }
}

pub fn theme_pair_json(dark_id: &str, light_id: &str) -> String {
    let dark = resolve_theme(true, dark_id);
    let light = resolve_theme(false, light_id);
    json!({
        "name": "Yard",
        "cssVars": {
            "theme": {
                "radius": "10px",
                "radius-pane": "10px",
                "radius-panel": "12px",
                "radius-row": "8px",
                "radius-field": "6px",
                "font-sans": "Segoe UI Variable Text, Segoe UI, SF Pro Text, system-ui, sans-serif",
                "font-mono": "Cascadia Code, Cascadia Mono, JetBrains Mono, Consolas, SF Mono, monospace"
            },
            "dark": dark.css_vars_json(),
            "light": light.css_vars_json()
        }
    })
    .to_string()
}

pub fn apply_theme_pair(dark_id: &str, light_id: &str) {
    let raw = theme_pair_json(dark_id, light_id);
    match nsh_base::tokens_of(Some(&raw)) {
        Ok(tokens) => set_tokens(tokens),
        Err(e) => log::warn!("failed to apply theme pair ({dark_id}, {light_id}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_rgb(hex: &str) -> (u8, u8, u8) {
        let s = hex.trim().trim_start_matches('#');
        assert!(
            (s.len() == 6 || s.len() == 8) && s.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid hex color: {hex}"
        );
        let r = u8::from_str_radix(&s[0..2], 16).unwrap();
        let g = u8::from_str_radix(&s[2..4], 16).unwrap();
        let b = u8::from_str_radix(&s[4..6], 16).unwrap();
        (r, g, b)
    }

    fn luminance(rgb: (u8, u8, u8)) -> f32 {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(rgb.0) + 0.7152 * ch(rgb.1) + 0.0722 * ch(rgb.2)
    }

    fn contrast(a: &str, b: &str) -> f32 {
        let la = luminance(parse_rgb(a));
        let lb = luminance(parse_rgb(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn all_themes_parse_cleanly_in_nsh_base() {
        for d in DARK_THEMES {
            for l in LIGHT_THEMES {
                let raw = theme_pair_json(d.id, l.id);
                let parsed = nsh_base::tokens_of(Some(&raw));
                assert!(parsed.is_ok(), "theme pair ({}, {}) failed: {:?}", d.id, l.id, parsed);
            }
        }
    }

    #[test]
    fn all_themes_meet_readability_contrast() {
        for t in all_themes() {
            let fg_c = contrast(t.foreground, t.pane);
            assert!(fg_c >= 7.0, "{} foreground/pane contrast too low: {fg_c:.2}", t.id);

            let sec_c = contrast(t.fg_secondary, t.pane);
            assert!(sec_c >= 5.0, "{} fg_secondary/pane contrast too low: {sec_c:.2}", t.id);

            let mut_c = contrast(t.fg_muted, t.pane);
            assert!(mut_c >= 4.0, "{} fg_muted/pane contrast too low: {mut_c:.2}", t.id);

            let pri_c = contrast(t.primary_foreground, t.primary);
            assert!(pri_c >= 4.5, "{} primary_foreground/primary contrast too low: {pri_c:.2}", t.id);

            let comment_c = contrast(t.syntax.comment, t.pane);
            assert!(comment_c >= 3.8, "{} syntax.comment/pane contrast too low: {comment_c:.2}", t.id);

            for (idx, c) in t.ansi.iter().enumerate() {
                let _ = parse_rgb(c);
                assert_eq!(c.len(), 7, "{} ansi[{idx}] must be #RRGGBB: {c}", t.id);
            }
        }
    }

    #[test]
    fn theme_json_matches_default_themes() {
        let bundled = include_str!("../../theme.json");
        let parsed = nsh_base::tokens_of(Some(bundled));
        assert!(parsed.is_ok(), "theme.json failed to parse: {:?}", parsed);
        let default_pair = theme_pair_json(DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME);
        let a: JsonValue = serde_json::from_str(bundled).unwrap();
        let b: JsonValue = serde_json::from_str(&default_pair).unwrap();
        assert_eq!(a, b, "theme.json should stay synchronized with YARD_NIGHT + YARD_DAY");
    }
}
