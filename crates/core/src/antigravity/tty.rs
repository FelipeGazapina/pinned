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

#[cfg(not(unix))]
mod sys {
    pub struct Raw;

    impl Raw {
        pub fn start() -> std::io::Result<Raw> {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }

    pub fn size() -> Option<(usize, usize)> {
        None
    }
}
