//! The terminal a session runs on: its raw mode and its size.

pub use sys::{size, Raw};

#[cfg(unix)]
mod sys {
    /// The terminal hands over each key as it is pressed, until this is dropped.
    pub struct Raw(libc::termios);

    impl Raw {
        pub fn start() -> std::io::Result<Raw> {
            let mut before = std::mem::MaybeUninit::uninit();
            // SAFETY: tcgetattr fills the termios it succeeds for, and tcsetattr only reads one.
            unsafe {
                if libc::tcgetattr(libc::STDIN_FILENO, before.as_mut_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let before = before.assume_init();
                let mut raw = before;
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(Raw(before))
            }
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: restores the termios `start` read from the same terminal.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSADRAIN, &self.0) };
        }
    }

    /// Its columns and rows.
    pub fn size() -> Option<(usize, usize)> {
        let mut size = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: TIOCGWINSZ writes one winsize.
        let read = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ as _, &mut size) };
        (read == 0 && size.ws_col > 0 && size.ws_row > 0).then_some((size.ws_col.into(), size.ws_row.into()))
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::*;

    /// The console hands over each key as a terminal's bytes and takes escape sequences, until this is dropped.
    pub struct Raw([(STD_HANDLE, CONSOLE_MODE); 2]);

    fn handle(of: STD_HANDLE) -> HANDLE {
        // SAFETY: only asks for a handle the process already has.
        unsafe { GetStdHandle(of) }
    }

    impl Raw {
        pub fn start() -> std::io::Result<Raw> {
            let mode = |of| {
                let mut mode = 0;
                // SAFETY: writes the one mode it is given.
                if unsafe { GetConsoleMode(handle(of), &mut mode) } == 0 { Err(std::io::Error::last_os_error()) } else { Ok(mode) }
            };
            let before = [(STD_INPUT_HANDLE, mode(STD_INPUT_HANDLE)?), (STD_OUTPUT_HANDLE, mode(STD_OUTPUT_HANDLE)?)];
            let raw = Raw(before);
            let input = before[0].1 & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT) | ENABLE_VIRTUAL_TERMINAL_INPUT;
            let output = before[1].1 | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            for (of, mode) in [(STD_INPUT_HANDLE, input), (STD_OUTPUT_HANDLE, output)] {
                // SAFETY: sets a mode on a console handle of this process.
                if unsafe { SetConsoleMode(handle(of), mode) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            // SAFETY: changes how this console reads and writes bytes, which is UTF-8 here.
            unsafe { (SetConsoleCP(65001), SetConsoleOutputCP(65001)) };
            Ok(raw)
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            for (of, mode) in self.0 {
                // SAFETY: restores the mode `start` read from the same handle.
                unsafe { SetConsoleMode(handle(of), mode) };
            }
        }
    }

    /// Its columns and rows.
    pub fn size() -> Option<(usize, usize)> {
        // SAFETY: an all-zero CONSOLE_SCREEN_BUFFER_INFO is valid, and the call writes one.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetConsoleScreenBufferInfo(handle(STD_OUTPUT_HANDLE), &mut info) } == 0 {
            return None;
        }
        let window = info.srWindow;
        Some(((window.Right - window.Left + 1).max(1) as usize, (window.Bottom - window.Top + 1).max(1) as usize))
    }
}
