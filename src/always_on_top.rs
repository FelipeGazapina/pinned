//! Always on top: whether the app is the floating panel or a normal window, which it is until the
//! user chooses. A window is born as one or the other and never changes; the other choice makes a
//! new window.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;

/// How a main window is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    App,
    Panel,
}

impl Mode {
    /// What the page reads in `window.__PINNED_WINDOW`.
    pub fn name(self) -> &'static str {
        match self {
            Mode::App => "app",
            Mode::Panel => "panel",
        }
    }
}

/// The choice, remembered across launches by a file in the app's config folder that holds `on` or
/// `off`. With no file, or one that says neither, the user never chose.
pub struct AlwaysOnTop {
    file: Option<PathBuf>,
    choice: Mutex<Option<bool>>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Choice {
    on: bool,
    chosen: bool,
}

impl AlwaysOnTop {
    pub fn load(config_dir: Option<PathBuf>) -> Self {
        let file = config_dir.map(|c| c.join("always-on-top"));
        let choice = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|text| parse(&text));
        AlwaysOnTop { file, choice: Mutex::new(choice) }
    }

    pub fn choice(&self) -> Choice {
        let choice = *self.choice.lock().unwrap();
        Choice { on: choice == Some(true), chosen: choice.is_some() }
    }

    pub fn mode(&self) -> Mode {
        if self.choice().on { Mode::Panel } else { Mode::App }
    }

    /// The new file takes the old one's place only once it is whole, so a failed save keeps the
    /// choice there was.
    pub fn save(&self, on: bool) -> Result<(), String> {
        if let Some(file) = &self.file {
            let whole = file.with_extension("new");
            file.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&whole, if on { "on" } else { "off" }))
                .and_then(|()| std::fs::rename(&whole, file))
                .map_err(|e| format!("could not save Always on top: {e}"))?;
        }
        *self.choice.lock().unwrap() = Some(on);
        Ok(())
    }
}

fn parse(text: &str) -> Option<bool> {
    match text.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNSET: Choice = Choice { on: false, chosen: false };
    const ON: Choice = Choice { on: true, chosen: true };
    const OFF: Choice = Choice { on: false, chosen: true };

    fn config(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-always-on-top-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn load(dir: &std::path::Path) -> AlwaysOnTop {
        AlwaysOnTop::load(Some(dir.to_owned()))
    }

    #[test]
    fn a_normal_window_until_the_user_chooses() {
        let dir = config("unset");
        assert_eq!(load(&dir).choice(), UNSET);
        assert_eq!(load(&dir).mode(), Mode::App);
    }

    #[test]
    fn each_choice_holds_across_launches() {
        let dir = config("reload");
        let first = load(&dir);
        first.save(true).unwrap();
        assert_eq!((first.choice(), first.mode()), (ON, Mode::Panel));
        assert_eq!((load(&dir).choice(), load(&dir).mode()), (ON, Mode::Panel));

        load(&dir).save(false).unwrap();
        assert_eq!((load(&dir).choice(), load(&dir).mode()), (OFF, Mode::App));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_says_neither_counts_as_unset() {
        let dir = config("unreadable");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("always-on-top");
        for bytes in [&b""[..], b"maybe", b"\xff\xfe"] {
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(load(&dir).choice(), UNSET, "{bytes:?}");
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(load(&dir).choice(), UNSET, "a folder in its place");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_choice_that_cannot_be_saved_changes_nothing() {
        let dir = config("unsaved");
        std::fs::write(&dir, "a file where the config folder goes").unwrap();
        let setting = load(&dir);
        let error = setting.save(true).unwrap_err();
        assert!(error.starts_with("could not save Always on top: "), "{error}");
        assert_eq!((setting.choice(), setting.mode()), (UNSET, Mode::App));
        std::fs::remove_file(dir).unwrap();
    }

    #[test]
    fn the_answer_the_settings_page_reads() {
        assert_eq!(serde_json::to_value(ON).unwrap(), serde_json::json!({ "on": true, "chosen": true }));
        assert_eq!(serde_json::to_value(UNSET).unwrap(), serde_json::json!({ "on": false, "chosen": false }));
    }
}
