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
    /// The user closed the window, with its button or the menu. `full_screen` is also true on the way in or out.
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

/// The main window the app destroyed last, and the one that takes its place. The old one keeps its
/// label until the system says it is gone, and its webview until that event has been handled. On
/// macOS that webview's end also takes away what serves the page of any webview made with its label
/// before then, so the next window waits here, and so does whoever asks for one meanwhile.
#[derive(Default)]
pub enum Retired<Next> {
    #[default]
    Gone,
    Leaving(Option<Next>),
}

impl<Next> Retired<Next> {
    /// Whether to destroy the window now, for `next` to follow. False when it is leaving already.
    pub fn retire(&mut self, next: Option<Next>) -> bool {
        if matches!(self, Retired::Leaving(_)) {
            return false;
        }
        *self = Retired::Leaving(next);
        true
    }

    /// Whether the window someone asks for now has to wait. If none waits yet, `next` does.
    pub fn waits(&mut self, next: Next) -> bool {
        match self {
            Retired::Gone => false,
            Retired::Leaving(waiting) => {
                waiting.get_or_insert(next);
                true
            }
        }
    }

    /// No window follows the one that is leaving, unless someone asks for it after this.
    pub fn call_off(&mut self) {
        if let Retired::Leaving(waiting) = self {
            *waiting = None;
        }
    }

    /// The retired window is gone with its webview. Returns the one to make now.
    pub fn gone(&mut self) -> Option<Next> {
        match std::mem::take(self) {
            Retired::Gone => None,
            Retired::Leaving(waiting) => waiting,
        }
    }
}

/// What macOS says of a window that goes into or out of full screen, which it animates.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, PartialEq)]
pub enum Passage {
    Starts,
    /// The window is in or out, or it failed to enter and is out.
    Ends,
    /// The window is still in full screen.
    FailsToLeave,
}

/// The main window's passage into or out of full screen, and the close that waits for its end.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub struct FullScreen {
    moving: bool,
    closing: bool,
}

#[cfg(any(target_os = "macos", test))]
impl FullScreen {
    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// The user closed the window, which must be out of full screen first.
    pub fn close(&mut self) {
        self.closing = true;
    }

    pub fn call_off(&mut self) {
        self.closing = false;
    }

    /// Whether to tell the window to leave full screen now. macOS takes no such order during a passage.
    pub fn must_leave(&self) -> bool {
        self.closing && !self.moving
    }

    /// Whether to close the `main` window again, now that its passage is over. The passage is of
    /// `window`, and changes nothing when that is another one; both are addresses. A failure to leave
    /// drops the close, so the user's next way out of full screen does not hide the window.
    pub fn passes(&mut self, passage: Passage, window: usize, main: Option<usize>) -> bool {
        if main != Some(window) {
            return false;
        }
        self.moving = passage == Passage::Starts;
        !self.moving && std::mem::take(&mut self.closing) && passage == Passage::Ends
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

    /// A window on its way out, with one at "its spot" to take its place.
    fn replaced() -> Retired<&'static str> {
        let mut main = Retired::default();
        assert!(main.retire(Some("its spot")));
        main
    }

    #[test]
    fn opening_the_app_while_the_window_is_replaced_waits_for_the_one_at_its_spot() {
        let mut main = replaced();
        assert!(main.waits("the first spot"), "a window made now would be blank");
        assert_eq!(main.gone(), Some("its spot"));
        assert_eq!(main.gone(), None, "one window follows");
        assert!(!main.waits("the first spot"), "with none on its way out it opens at once");
    }

    #[test]
    fn opening_the_app_while_the_window_goes_for_good_brings_one_back() {
        let mut main = Retired::default();
        assert!(main.retire(None));
        assert!(main.waits("the first spot"));
        assert_eq!(main.gone(), Some("the first spot"));
    }

    #[test]
    fn going_without_a_window_calls_off_the_one_that_waits() {
        let mut main = replaced();
        main.call_off();
        assert_eq!(main.gone(), None);

        main.call_off();
        assert!(!main.waits("the first spot"), "nothing is on its way out, so nothing would end the wait");
    }

    #[test]
    fn a_window_on_its_way_out_is_not_retired_again() {
        let mut main = replaced();
        assert!(!main.retire(Some("the spot of a window half gone")));
        assert!(!main.retire(None));
        assert_eq!(main.gone(), Some("its spot"));
        assert!(main.retire(None), "the next window can go too");
    }

    /// Whether the main window is closed again after each of `passages`.
    fn closes<const N: usize>(main: &mut FullScreen, passages: [Passage; N]) -> [bool; N] {
        passages.map(|passage| main.passes(passage, 1, Some(1)))
    }

    /// A window in full screen that was closed and is on its way out.
    fn leaving() -> FullScreen {
        let mut main = FullScreen::default();
        main.close();
        assert!(main.must_leave());
        assert_eq!(closes(&mut main, [Passage::Starts]), [false]);
        main
    }

    #[test]
    fn a_window_closed_twice_on_its_way_out_closes_once_at_the_end() {
        let mut main = leaving();
        main.close();
        assert!(!main.must_leave(), "it is leaving already");
        assert_eq!(closes(&mut main, [Passage::Ends, Passage::Ends]), [true, false]);
    }

    #[test]
    fn a_close_after_a_failure_to_leave_tries_again() {
        let mut main = leaving();
        assert_eq!(closes(&mut main, [Passage::FailsToLeave]), [false]);
        assert!(!main.is_moving());
        main.close();
        assert!(main.must_leave());
        assert_eq!(closes(&mut main, [Passage::Starts, Passage::Ends]), [false, true]);
    }

    #[test]
    fn leaving_by_the_green_button_after_a_failure_does_not_close_the_window() {
        assert_eq!(closes(&mut leaving(), [Passage::FailsToLeave, Passage::Starts, Passage::Ends]), [false; 3]);
    }

    #[test]
    fn a_close_on_the_way_in_waits_for_the_end_and_is_not_kept_after_it() {
        let mut main = FullScreen::default();
        assert_eq!(closes(&mut main, [Passage::Starts]), [false]);
        assert!(main.is_moving());
        main.close();
        assert!(!main.must_leave(), "macOS would not take the order yet");
        assert_eq!(closes(&mut main, [Passage::Ends]), [true], "from full screen, or from a failure to enter it");
        assert_eq!(closes(&mut main, [Passage::Starts, Passage::Ends]), [false; 2]);
    }

    #[test]
    fn another_window_leaving_full_screen_does_not_close_the_main_one() {
        let mut main = leaving();
        assert!(!main.passes(Passage::Ends, 2, Some(1)));
        assert!(!main.passes(Passage::Ends, 2, None), "the main window is gone");
        assert!(main.is_moving(), "the main window is still on its way out");
        assert_eq!(closes(&mut main, [Passage::Ends]), [true]);
    }

    #[test]
    fn opening_the_app_calls_the_close_off() {
        let mut main = leaving();
        main.call_off();
        assert_eq!(closes(&mut main, [Passage::Ends]), [false]);
    }
}
