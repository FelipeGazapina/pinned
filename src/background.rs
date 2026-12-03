//! Run in the background: the app keeps its sessions, its hub link and everything the web app asks
//! of it, with no window at all. The window's webview is destroyed rather than hidden, since the
//! point is the memory it holds.

use crate::always_on_top::Mode;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a switch says when the app is not signed in to a hub.
pub const NEEDS_HUB: &str = "sign in to a hub first: with no window, the web app is how you reach this machine";

/// The setting, remembered across launches by a file in the app's config folder that exists while it is on.
pub struct Background {
    flag: Option<PathBuf>,
    on: AtomicBool,
}

impl Background {
    pub fn load(config_dir: Option<PathBuf>) -> Self {
        let flag = config_dir.map(|c| c.join("run-in-background"));
        let on = flag.as_ref().is_some_and(|f| f.exists());
        Background { flag, on: AtomicBool::new(on) }
    }

    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    pub fn save(&self, on: bool) -> Result<(), String> {
        if let Some(flag) = &self.flag {
            let written = match (on, flag.parent()) {
                (true, Some(dir)) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(flag, "")),
                (true, None) => std::fs::write(flag, ""),
                (false, _) => std::fs::remove_file(flag).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
            };
            written.map_err(|e| format!("could not save Run in the background: {e}"))?;
        }
        self.on.store(on, Ordering::SeqCst);
        Ok(())
    }
}

/// What asks the app whether it should have its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moment {
    /// A launch, or the setting changed: the setting decides.
    Settle,
    /// The user closed the window, with its button or the menu, and it fills the screen or not.
    Closed { full_screen: bool },
    /// The user opened the app again while it runs, from Finder, Spotlight, the Dock or the menu bar icon.
    Reopen,
}

/// What becomes of the main window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fate {
    Shown,
    /// Out of sight with its page as it was, so a reopen brings the same screen back at once.
    Hidden,
    /// Destroyed, for the memory its webview holds.
    Gone,
    /// Still closing: it leaves full screen, and is closed again when that ends.
    LeavesFullScreen,
}

/// What `moment` makes of a window born as `mode`, with Run in the background `on`. Signed out, no
/// web app can reach the machine, so the setting holds only while `signed_in`. A reopen shows the
/// window for this run whatever the setting: a user whose hub is out of reach still gets it back.
/// The panel has no close button, so it stays up unless the setting takes it.
pub fn fate(moment: Moment, mode: Mode, on: bool, signed_in: bool) -> Fate {
    match (moment, mode) {
        (Moment::Reopen, _) => Fate::Shown,
        (Moment::Closed { full_screen: true }, Mode::App) => Fate::LeavesFullScreen,
        _ if on && signed_in => Fate::Gone,
        (Moment::Closed { .. }, Mode::App) => Fate::Hidden,
        _ => Fate::Shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pinned-background-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_setting_holds_across_launches() {
        let dir = config();
        assert!(!Background::load(Some(dir.clone())).is_on(), "off until turned on");

        Background::load(Some(dir.clone())).save(true).unwrap();
        let relaunched = Background::load(Some(dir.clone()));
        assert!(relaunched.is_on(), "a launch reads it back on");

        relaunched.save(false).unwrap();
        assert!(!relaunched.is_on());
        assert!(!Background::load(Some(dir.clone())).is_on(), "a launch reads it back off");
        relaunched.save(false).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_a_config_folder_it_lasts_for_the_run() {
        let background = Background::load(None);
        background.save(true).unwrap();
        assert!(background.is_on());
    }

    /// The fates with the setting off signed out, off signed in, on signed out, and on signed in.
    fn fates(moment: Moment, mode: Mode) -> [Fate; 4] {
        [(false, false), (false, true), (true, false), (true, true)].map(|(on, signed_in)| fate(moment, mode, on, signed_in))
    }

    #[test]
    fn a_launch_opens_no_window_only_when_on_and_signed_in() {
        for mode in [Mode::App, Mode::Panel] {
            assert_eq!(fates(Moment::Settle, mode), [Fate::Shown, Fate::Shown, Fate::Shown, Fate::Gone], "{mode:?}");
        }
    }

    #[test]
    fn a_reopen_always_shows_the_window() {
        for mode in [Mode::App, Mode::Panel] {
            assert_eq!(fates(Moment::Reopen, mode), [Fate::Shown; 4], "{mode:?}");
        }
    }

    #[test]
    fn closing_hides_the_window_and_destroys_it_only_when_on_and_signed_in() {
        assert_eq!(fates(Moment::Closed { full_screen: false }, Mode::App), [Fate::Hidden, Fate::Hidden, Fate::Hidden, Fate::Gone]);
    }

    #[test]
    fn a_window_in_full_screen_leaves_it_before_it_closes() {
        assert_eq!(fates(Moment::Closed { full_screen: true }, Mode::App), [Fate::LeavesFullScreen; 4]);
    }

    #[test]
    fn the_panel_is_never_hidden() {
        for full_screen in [false, true] {
            assert_eq!(fates(Moment::Closed { full_screen }, Mode::Panel), [Fate::Shown, Fate::Shown, Fate::Shown, Fate::Gone]);
        }
    }
}
