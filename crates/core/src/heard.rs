//! When a socket last read a byte. A peer still sending one frame too big to finish within a
//! silence window completes no frame for that long, yet it is not silent: its bytes keep arriving.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

/// When a [`Heard`] stream last read a byte. Clones share it.
#[derive(Clone, Debug)]
pub struct LastHeard(Arc<Mutex<Instant>>);

impl LastHeard {
    /// Returns once `window` passes with no byte read.
    pub async fn silence(&self, window: Duration) {
        loop {
            let ends = *self.0.lock().unwrap() + window;
            if Instant::now() >= ends {
                return;
            }
            tokio::time::sleep_until(ends).await;
        }
    }
}

/// A byte stream that notes in its [`LastHeard`] each read that brings bytes.
#[derive(Debug)]
pub struct Heard<S> {
    stream: S,
    last: LastHeard,
}

impl<S> Heard<S> {
    pub fn new(stream: S) -> Heard<S> {
        Heard { stream, last: LastHeard(Arc::new(Mutex::new(Instant::now()))) }
    }

    pub fn last(&self) -> LastHeard {
        self.last.clone()
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Heard<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, buf);
        if buf.filled().len() > before {
            *self.last.0.lock().unwrap() = Instant::now();
        }        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Heard<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads at most one byte, answering how many came.
    async fn read_one(stream: &mut Heard<&[u8]>) -> usize {
        let mut byte = [0u8; 1];
        std::future::poll_fn(|cx| {
            let mut buf = ReadBuf::new(&mut byte);
            Pin::new(&mut *stream).poll_read(cx, &mut buf).map_ok(|()| buf.filled().len())
        })
        .await
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn silence_comes_a_window_after_the_last_read_that_brought_bytes() {
        let mut stream = Heard::new(&b"abc"[..]);
        let (heard, start) = (stream.last(), Instant::now());
        let mut read = vec![];
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            read.push(read_one(&mut stream).await);
        }
        heard.silence(Duration::from_secs(2)).await;
        assert_eq!(read, [1, 1, 1, 0]);
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }
}
