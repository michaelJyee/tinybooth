//! Settings for the whole app (not one profile), kept in `settings.json`
//! next to the profiles and shared by the app and the command line.
//!
//! ```json
//! { "folder_names": { "numbered": true, "word": "take" } }
//! ```

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::naming;
use crate::profile::config_dir;

/// The word in numbered folder names unless another is chosen: `take_1`.
pub const DEFAULT_WORD: &str = "take";
const MAX_WORD_CHARS: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder_names: FolderNames,
}

/// How each recording's folder is named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderNames {
    /// `take_1`, `take_2`, … If false: the date and time, `2026-12-28_14-30-05`.
    pub numbered: bool,
    /// The word before the number.
    pub word: String,
}

impl Default for FolderNames {
    fn default() -> Self {
        FolderNames {
            numbered: true,
            word: DEFAULT_WORD.into(),
        }
    }
}

impl FolderNames {
    /// Numbered names with `word`, tidied so it's safe in a folder name.
    pub fn numbered(word: &str) -> Self {
        FolderNames {
            numbered: true,
            word: clean_word(word),
        }
    }

    /// What a recording started now in `root` would be called.
    pub fn next_now(&self, root: &Path) -> String {
        self.next(root, &Local::now())
    }

    /// The name the next recording in `root` gets. Numbers go up from the
    /// highest one there, so a deleted take leaves a gap instead of a later
    /// recording appearing among the earlier ones.
    pub fn next<Tz: TimeZone>(&self, root: &Path, time: &DateTime<Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        if !self.numbered {
            return naming::session_dir_name(time);
        }
        // Cleaned again: the file may have been edited by hand.
        let word = clean_word(&self.word);
        let highest = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| number_of(entry.file_name().to_str()?, &word))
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
/// system could trip over. Empty becomes [`DEFAULT_WORD`].
fn clean_word(word: &str) -> String {
    let kept: String = word
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(MAX_WORD_CHARS)
        .collect();
    let trimmed = kept.trim_matches([' ', '_', '-']);
    if trimmed.is_empty() {
        DEFAULT_WORD.into()
    } else {
        trimmed.into()
    }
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
    use chrono::Utc;

    fn next(names: &FolderNames, root: &Path) -> String {
        names.next(root, &Utc.with_ymd_and_hms(2026, 12, 28, 14, 30, 5).unwrap())
    }

    #[test]
    fn numbers_go_up_from_the_highest() {
        let root = tempfile::tempdir().unwrap();
        let names = FolderNames::default();
        assert_eq!(next(&names, root.path()), "take_1");
        assert_eq!(next(&names, &root.path().join("missing")), "take_1");
        for dir in [
            "take_1",
            "Take_9",
            "take_10",
            "session_40",
            "take_x",
            "take_",
            "2026-12-28_14-30-05",
        ] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        assert_eq!(next(&names, root.path()), "take_11");
        assert_eq!(next(&FolderNames::numbered("session"), root.path()), "session_41");
        assert_eq!(next(&FolderNames::numbered("Episode"), root.path()), "Episode_1");
    }

    #[test]
    fn date_names() {
        let names = FolderNames {
            numbered: false,
            ..FolderNames::default()
        };
        assert_eq!(next(&names, Path::new("/nowhere")), "2026-12-28_14-30-05");
    }

    #[test]
    fn words_are_safe_folder_names() {
        for (typed, word) in [
            ("My Show", "My Show"),
            ("../../etc", "etc"),
            (" a/b:c ", "abc"),
            ("take_", "take"),
            ("Aufnahme-Übung", "Aufnahme-Übung"),
            ("...", "take"),
            ("", "take"),
        ] {
            assert_eq!(FolderNames::numbered(typed).word, word, "{typed:?}");
        }
        assert_eq!(FolderNames::numbered(&"x".repeat(200)).word.len(), MAX_WORD_CHARS);
        // Also when the settings file was edited by hand.
        let edited = FolderNames {
            numbered: true,
            word: "../up".into(),
        };
        assert_eq!(next(&edited, Path::new("/nowhere")), "up_1");
    }

    #[test]
    fn saves_and_loads_and_survives_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/settings.json");
        let store = SettingsStore::new(&path);
        assert_eq!(store.load(), Settings::default());
        let settings = Settings {
            folder_names: FolderNames::numbered("session"),
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(store.load(), Settings::default());
    }
}
