//! When a socket last heard from its peer. A peer still sending, or still taking, one frame too big
//! to cross within a silence window completes no frame for that long, yet it is not silent: its
//! bytes keep arriving, or the bytes sent to it keep leaving.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

/// When a [`Heard`] stream last heard from its peer. Clones share it.
#[derive(Clone, Debug)]
pub struct LastHeard(Arc<Mutex<Instant>>);

impl LastHeard {
    /// Returns once `window` passes without hearing from the peer.
    pub async fn silence(&self, window: Duration) {
        loop {
            let ends = *self.0.lock().unwrap() + window;
            if Instant::now() >= ends {
                return;
            }
            tokio::time::sleep_until(ends).await;
        }
    }

    fn stamp(&self) {
        *self.0.lock().unwrap() = Instant::now();
    }
}

/// A byte stream that hears its peer in each read that brings bytes, and in each write that goes
/// on after waiting: a full send buffer only frees space as the peer takes bytes. A write that
/// never waited only filled a buffer, which says nothing of the peer, and neither does a write
/// that waited only because its task spent its turn with tokio.
#[derive(Debug)]
pub struct Heard<S> {
    stream: S,
    last: LastHeard,
    waited: bool,
}

impl<S> Heard<S> {
    pub fn new(stream: S) -> Heard<S> {
        Heard { stream, last: LastHeard(Arc::new(Mutex::new(Instant::now()))), waited: false }
    }

    pub fn last(&self) -> LastHeard {
        self.last.clone()
    }

    fn wrote(&mut self, wrote: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        match wrote {
            Poll::Pending => self.waited |= tokio::task::coop::has_budget_remaining(),
            Poll::Ready(Ok(1..)) if std::mem::take(&mut self.waited) => self.last.stamp(),
            Poll::Ready(_) => {}
        }
        wrote
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Heard<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.last.stamp();
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Heard<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.wrote(wrote)
    }

    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.wrote(wrote)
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

    #[tokio::test(start_paused = true)]
    async fn silence_comes_a_window_after_the_peer_last_took_bytes_a_write_waited_on() {
        let (near, mut far) = tokio::io::duplex(8);
        let mut near = Heard::new(near);
        let (heard, start) = (near.last(), Instant::now());
        let second = |at: u64| tokio::time::sleep_until(start + Duration::from_secs(at));
        let writing = async {
            second(1).await;
            near.write_all(&[1; 4]).await.unwrap();
            second(2).await;
            near.write_all(&[2; 8]).await.unwrap();
            second(4).await;
            near.write_all(&[3]).await.unwrap();
        };
        let reading = async {
            second(3).await;
            let mut taken = vec![0u8; 12];
            far.read_exact(&mut taken).await.unwrap();
            taken
        };
        let ((), taken) = tokio::join!(writing, reading);
        heard.silence(Duration::from_secs(2)).await;
        assert_eq!(taken, [1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn silence_comes_a_window_after_start_when_writes_wait_only_for_their_turn_and_the_peer_takes_nothing() {
        let (near, _far) = tokio::io::duplex(1 << 20);
        let mut near = Heard::new(near);
        let (heard, start) = (near.last(), Instant::now());
        let mut written = 0;
        let writing = async {
            for round in 0..10 {
                tokio::time::sleep_until(start + Duration::from_millis(500 + 1000 * round)).await;
                for _ in 0..1000 {
                    near.write_all(&[1]).await.unwrap();
                    written += 1;
                }
            }
        };
        tokio::select! {
            () = heard.silence(Duration::from_secs(2)) => {}
            () = writing => {}
        }
        assert_eq!(written, 2000);
        assert_eq!(start.elapsed(), Duration::from_secs(2));
    }
}
