use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub accent: String,
    pub editor_font: String,
    pub interface_font: String,
    /// Show formatting and note markers on every line, not just the one being edited.
    pub show_markers: bool,
    pub font_size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    /// Extra space between paragraphs, in lines of text.
    pub paragraph_gap: f32,
    /// First-line indent of each paragraph while writing, in en spaces (half an em each); 0 for
    /// none. The preview indents as the export preset does instead.
    pub indent: u8,
    #[serde(default)]
    pub max_width: Option<f32>,
    pub typewriter: bool,
    /// Justify all prose in the editor (notes excepted); left-aligned when off.
    #[serde(default)]
    pub justify: bool,
    /// Save chapters shortly after typing stops.
    pub autosave: bool,
    /// How often the `.jw` file is rewritten from the working copy, in minutes.
    pub repack_minutes: u32,
    /// The marker for notes, such as `$$`. Stored text does not depend on it.
    pub note_marker: String,
    /// Colour of notes (`#rrggbb`); empty for the accent colour.
    pub note_color: String,
    pub note_italic: bool,
    pub hide_notes: bool,
    /// Short movement effects, such as the glide to a scene.
    pub animations: bool,
    /// Let the text edit scene names. Off: names change only in the Scenes panel.
    pub edit_scene_names: bool,
    /// Keep notes in the preview view. Off by default: the preview shows the text as exported.
    pub preview_notes: bool,
    /// Underline possible spelling mistakes.
    pub spellcheck: bool,
    /// Export preset the Export command starts from.
    pub default_preset: String,
    /// OAuth app registrations for cloud saving. Empty: that service cannot be connected.
    pub onedrive_client_id: String,
    pub google_client_id: String,
    /// Google issues one for desktop apps; it is not a secret.
    pub google_client_secret: String,
    pub keymap: BTreeMap<String, String>,
    /// Whether Windows is currently in light mode; only used when `theme` is "system".
    #[serde(skip)]
    pub system_light: bool,
    /// Show the text as it will be exported (hidden markers, first-line indent) instead of raw.
    /// Not saved: every launch starts raw. The three fields after it are filled in from the export
    /// preset each time the editor is painted.
    #[serde(skip)]
    pub preview: bool,
    /// First-line indent in en spaces (half an em each).
    #[serde(skip)]
    pub preview_indent: u8,
    /// No indent on the first paragraph of a chapter or after a scene break.
    #[serde(skip)]
    pub preview_flush: bool,
    #[serde(skip)]
    pub preview_justify: bool,
    /// What [`Settings::parse`] set back to its default, one line per entry, for the program to show.
    #[serde(skip)]
    pub warnings: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            accent: "#d9aa72".into(),
            editor_font: crate::fonts::DEFAULT_EDITOR_FONT.into(),
            interface_font: crate::platform::default_sans().into(),
            show_markers: false,
            font_size: 18.,
            line_height: 1.6,
            paragraph_gap: 0.4,
            indent: 3,
            max_width: Some(720.),
            typewriter: false,
            autosave: true,
            repack_minutes: 3,
            note_marker: "$$".into(),
            note_color: String::new(),
            note_italic: true,
            hide_notes: false,
            animations: true,
            edit_scene_names: false,
            preview_notes: false,
            spellcheck: true,
            default_preset: String::new(),
            onedrive_client_id: String::new(),
            google_client_id: String::new(),
            google_client_secret: String::new(),
            keymap: BTreeMap::new(),
            system_light: false,
            justify: false,
            preview: false,
            preview_indent: 0,
            preview_flush: true,
            preview_justify: false,
            warnings: Vec::new(),
        }
    }
}
impl Settings {
    /// Reads `settings.toml`. Only a file that is not TOML at all is an error: an entry with a bad
    /// value, an unknown keymap command or a broken shortcut keeps its default, the rest of the
    /// file is kept, and each such entry is listed in `warnings`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut warnings = Vec::new();
        // The defaults as a missing key gives them, then each entry of the file on top, alone.
        let empty: Self = toml::from_str("").expect("Defaults deserialize");
        let mut base: toml::Table = toml::from_str(&empty.serialize()).expect("Defaults round-trip");
        let mut settings = empty;
        for (key, value) in &table {
            if key == "keymap" {
                continue;
            }
            let mut trial = base.clone();
            trial.insert(key.clone(), value.clone());
            match toml::Value::Table(trial).try_into::<Self>().map_err(|e| e.message().to_owned()).and_then(|s| s.problem().map_or(Ok(s), Err)) {
                Ok(parsed) => {
                    base.insert(key.clone(), value.clone());
                    settings = parsed;
                }
                Err(error) => warnings.push(format!("{key}: {error}")),
            }
        }
        settings.keymap = BTreeMap::new();
        if let Some(keymap) = table.get("keymap") {
            match keymap.as_table() {
                Some(keymap) => settings.keymap = super::commands::checked_keymap(keymap, &mut warnings),
                None => warnings.push("keymap: not a table".into()),
            }
        }
        settings.warnings = warnings;
        Ok(settings)
    }
    /// The first value out of range, if any; the keymap is checked on its own.
    fn problem(&self) -> Option<String> {
        if !["light", "dark", "system"].contains(&self.theme.as_str()) {
            return Some("Theme must be light, dark or system".into());
        }
        if !(10.0..=48.0).contains(&self.font_size) || !self.font_size.is_finite() {
            return Some("Font size must be between 10 and 48".into());
        }
        if self
            .max_width
            .is_some_and(|w| !w.is_finite() || !(240.0..=10000.0).contains(&w))
        {
            return Some("Maximum width must be between 240 and 10000 pixels".into());
        }
        if self.accent.len() != 7
            || !self.accent.starts_with('#')
            || u32::from_str_radix(&self.accent[1..], 16).is_err()
        {
            return Some("Accent must be a hex color, such as #d9aa72".into());
        }
        if !(1.0..=3.0).contains(&self.line_height) || !self.line_height.is_finite() {
            return Some("Line height must be between 1.0 and 3.0".into());
        }
        if !(0.0..=2.0).contains(&self.paragraph_gap) {
            return Some("Space between paragraphs must be between 0 and 2 lines".into());
        }
        if self.indent > 12 {
            return Some("First-line indent must be between 0 and 12".into());
        }
        if !(1..=60).contains(&self.repack_minutes) {
            return Some("The file is saved every 1 to 60 minutes".into());
        }
        if let Err(error) = super::notes::Marker::new(&self.note_marker) {
            return Some(error);
        }
        if !self.note_color.is_empty()
            && (self.note_color.len() != 7
                || !self.note_color.starts_with('#')
                || u32::from_str_radix(&self.note_color[1..], 16).is_err())
        {
            return Some("Note colour must be a hex colour such as #8a8175, or empty".into());
        }
        None
    }
    pub fn serialize(&self) -> String {
        toml::to_string_pretty(self).expect("Serialize validated settings")
    }
    pub fn light(&self) -> bool {
        self.theme == "light" || (self.theme == "system" && self.system_light)
    }
    pub fn marker(&self) -> super::notes::Marker {
        super::notes::Marker::new(&self.note_marker).unwrap_or_default()
    }
    /// The note colour, or `None` for the theme's muted colour.
    pub fn note_colour(&self) -> Option<u32> {
        u32::from_str_radix(self.note_color.trim_start_matches('#'), 16).ok().filter(|_| self.note_color.len() == 7)
    }
    pub fn accent_color(&self) -> u32 {
        u32::from_str_radix(self.accent.trim_start_matches('#'), 16).unwrap_or(0xd9aa72)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// The `.jw` project that was open.
    pub project: Option<PathBuf>,
    pub split: Option<SessionSplit>,
    pub tree_width: f32,
    pub outline_width: f32,
    pub show_tree: bool,
    pub show_outline: bool,
    /// Recently opened projects, newest first.
    pub recent: Vec<PathBuf>,
    pub window: Option<WindowState>,
    /// `.jw` files have been associated with the program (Windows).
    pub file_type: bool,
}
/// Outer window position and inner size in physical pixels.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}
#[derive(Serialize, Deserialize)]
pub enum SessionSplit {
    Pane {
        tabs: Vec<SessionTab>,
        active: usize,
    },
    Split {
        down: bool,
        ratio: f32,
        first: Box<SessionSplit>,
        second: Box<SessionSplit>,
    },
}
#[derive(Serialize, Deserialize)]
pub struct SessionTab {
    /// Path of the chapter or page file inside the project.
    pub path: PathBuf,
    pub cursor: usize,
    pub top: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_and_device_session_round_trip_separately() {
        let mut settings = Settings::default();
        settings.max_width = None;
        settings.keymap.insert("bold".into(), "Ctrl+Alt+B".into());
        let parsed = Settings::parse(&settings.serialize()).unwrap();
        assert!(parsed.max_width.is_none());
        assert_eq!(parsed.keymap["bold"], "Ctrl+Alt+B");
        settings.accent = "invalid".into();
        settings.font_size = 22.;
        let parsed = Settings::parse(&settings.serialize()).unwrap();
        assert_eq!((parsed.accent.as_str(), parsed.font_size), (Settings::default().accent.as_str(), 22.));
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
        assert!(Settings::parse("font_size = ").is_err(), "not TOML");
        let session = Session {
            project: Some(PathBuf::from("C:/notes/novel.jw")),
            split: Some(SessionSplit::Split {
                down: false,
                ratio: 0.4,
                first: Box::new(SessionSplit::Pane {
                    active: 0,
                    tabs: vec![SessionTab {
                        path: "chapters/note.txt".into(),
                        cursor: 42,
                        top: 12,
                    }],
                }),
                second: Box::new(SessionSplit::Pane {
                    active: 0,
                    tabs: vec![],
                }),
            }),
            ..Session::default()
        };
        let source = toml::to_string_pretty(&session).unwrap();
        let restored: Session = toml::from_str(&source).unwrap();
        assert!(matches!(
            restored.split,
            Some(SessionSplit::Split { down: false, .. })
        ));
        assert!(!source.contains("editor_font"));
    }
    #[test]
    fn one_bad_entry_keeps_the_rest_and_a_chosen_shortcut_wins() {
        let text = "theme = \"purple\"\nparagraph_gap = 1.5\nfont_size = \"big\"\n[keymap]\nexport = \"Ctrl+B\"\nitalics = \"Ctrl+K\"\nsave = \"Ctrl+Ctrl+S\"\nfont_larger = \"Ctrl+Plus\"\n";
        let s = Settings::parse(text).unwrap();
        assert_eq!((s.theme.as_str(), s.paragraph_gap, s.font_size), ("dark", 1.5, 18.));
        assert_eq!(s.warnings.len(), 4, "{:?}", s.warnings);
        assert_eq!(s.keymap.get("export").map(String::as_str), Some("Ctrl+B"));
        assert_eq!(s.keymap.get("bold").map(String::as_str), Some(""), "Bold loses Ctrl+B");
        assert!(!s.keymap.contains_key("italics") && !s.keymap.contains_key("save"));
        use super::super::commands::{resolve, Command};
        assert_eq!(resolve("b", true, false, false, &s.keymap), Some(Command::Export));
        assert_eq!(resolve("+", true, true, false, &s.keymap), Some(Command::FontLarger));
        let max_width_off = Settings::parse("max_width = 300.0\n").unwrap();
        assert_eq!(max_width_off.max_width, Some(300.));
        assert_eq!(Settings::parse("").unwrap().max_width, None, "a missing key gives what it gave before");
    }
}
