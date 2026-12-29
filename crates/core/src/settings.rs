//! Settings for the whole app (not one profile), kept in `settings.json`
//! next to the profiles and shared by the app and the command line.
//!
//! ```json
//! { "folder_names": { "word": "episode" } }
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::profile::config_dir;

/// The word in folder names unless another is chosen: `recording_1`.
pub const DEFAULT_WORD: &str = "recording";
const MAX_WORD_CHARS: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder_names: FolderNames,
}

/// How each recording's folder is named: a word and a number, `episode_1`,
/// `episode_2`, …
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderNames {
    /// The word before the number. Empty: [`DEFAULT_WORD`].
    pub word: String,
}

impl FolderNames {
    pub fn new(word: &str) -> Self {
        FolderNames {
            word: clean_word(word),
        }
    }

    /// The name the next recording in `root` gets. Numbers go up from the
    /// highest one there, so a deleted take leaves a gap instead of a later
    /// recording appearing among the earlier ones.
    pub fn next(&self, root: &Path) -> String {
        // Cleaned again: the file may have been edited by hand.
        let cleaned = clean_word(&self.word);
        let word = if cleaned.is_empty() {
            DEFAULT_WORD
        } else {
            &cleaned
        };
        let highest = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| number_of(entry.file_name().to_str()?, word))
            .max()
            .unwrap_or(0);
        format!("{word}_{}", highest.saturating_add(1))
    }
}

/// `take_12` → 12, if the word matches (`Take_12` too: most Mac disks don't
/// tell upper and lower case apart).
fn number_of(folder: &str, word: &str) -> Option<u32> {
    let (before, number) = folder.rsplit_once('_')?;
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    (digits && before.to_lowercase() == word.to_lowercase())
        .then(|| number.parse().ok())
        .flatten()
}

/// Letters (of any language), digits, spaces, `-` and `_`; nothing a file
/// system could trip over.
fn clean_word(word: &str) -> String {
    let kept: String = word
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(MAX_WORD_CHARS)
        .collect();
    kept.trim_matches([' ', '_', '-']).into()
}

/// Reads and writes the settings file.
#[derive(Clone, Debug)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        SettingsStore { path: path.into() }
    }

    /// The file the app and the command line share.
    pub fn open_default() -> Self {
        Self::new(config_dir().join("settings.json"))
    }

    /// The saved settings, or the defaults if there are none (or the file
    /// can't be read: settings should never stop anyone from recording).
    pub fn load(&self) -> Settings {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io("creating", dir, e))?;
        }
        let json = serde_json::to_string_pretty(settings)?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json + "\n").map_err(|e| Error::io("writing", &tmp, e))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| Error::io("writing", &self.path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_go_up_from_the_highest() {
        let root = tempfile::tempdir().unwrap();
        let names = FolderNames::default();
        assert_eq!(names.next(root.path()), "recording_1");
        assert_eq!(names.next(&root.path().join("missing")), "recording_1");
        for dir in [
            "recording_1",
            "Recording_9",
            "recording_10",
            "take_40",
            "recording_x",
            "recording_",
            "2026-12-28_14-30-05",
        ] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        assert_eq!(names.next(root.path()), "recording_11");
        assert_eq!(FolderNames::new("take").next(root.path()), "take_41");
        assert_eq!(FolderNames::new("Episode").next(root.path()), "Episode_1");
    }

    #[test]
    fn words_are_safe_folder_names() {
        for (typed, word) in [
            ("My Show", "My Show"),
            ("../../etc", "etc"),
            (" a/b:c ", "abc"),
            ("take_", "take"),
            ("Aufnahme-Übung", "Aufnahme-Übung"),
            ("...", ""),
            ("", ""),
        ] {
            assert_eq!(FolderNames::new(typed).word, word, "{typed:?}");
        }
        assert_eq!(FolderNames::new(&"x".repeat(200)).word.len(), MAX_WORD_CHARS);
        // Also when the settings file was edited by hand.
        let edited = FolderNames { word: "../up".into() };
        assert_eq!(edited.next(Path::new("/nowhere")), "up_1");
    }

    #[test]
    fn saves_and_loads_and_survives_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/settings.json");
        let store = SettingsStore::new(&path);
        assert_eq!(store.load(), Settings::default());
        let settings = Settings {
            folder_names: FolderNames::new("session"),
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(store.load(), Settings::default());
    }
}
