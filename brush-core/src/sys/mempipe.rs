//! In-memory pipes, used on platforms without native pipe support.
//!
//! Neither `wasm32-wasip2` nor `wasm32-unknown-unknown` provides a pipe
//! primitive, so `std::io::pipe()` fails on both. These types stand in for it
//! with a shared, bounded byte buffer, and are what `sys::pipes` resolves to on
//! those targets.
//!
//! The implementation is portable and compiled on every platform so that its
//! behavior is covered by the ordinary test suite, not only by builds for the
//! targets that depend on it.
//!
//! The semantics differ from a real pipe in two ways that callers need to know
//! about:
//!
//! * **Writes never block.** A real pipe blocks the writer once its buffer
//!   fills, resuming when the reader drains it. Blocking is not available here:
//!   these platforms are single-threaded, and the shell's builtins perform
//!   synchronous I/O, so a blocked writer would stall the executor that would
//!   otherwise run the reader. Instead, writing past [`DEFAULT_CAPACITY`]
//!   fails with [`std::io::ErrorKind::BrokenPipe`], which the shell already
//!   treats as an ordinary "downstream went away" condition.
//! * **Reads do not wait.** If the buffer is empty while a writer is still
//!   live, [`PipeReader::read`] reports [`std::io::ErrorKind::WouldBlock`]
//!   rather than a premature end-of-file. Reporting EOF would silently produce
//!   wrong output; the error is loud and identifies the pipeline as one that
//!   needs real streaming.
//!
//! Pipelines still work because their stages are awaited in order, so each
//! stage finishes and drops its write end before the next one runs. Callers
//! that read from an async context can recover from `WouldBlock` by yielding
//! and retrying; see `sys::async_pipe`.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

/// Maximum number of bytes an in-memory pipe will hold.
///
/// Deliberately far larger than a typical OS pipe buffer (64 KB on Linux), so
/// that it only comes into play for genuinely runaway output rather than for
/// ordinary command results.
pub const DEFAULT_CAPACITY: usize = 8 * 1024 * 1024;

/// Buffer shared between the two ends of a pipe.
struct Shared {
    /// Bytes written but not yet read.
    buffer: VecDeque<u8>,
    /// Number of live write ends.
    writers: usize,
    /// Number of live read ends.
    readers: usize,
    /// Maximum number of bytes [`Self::buffer`] may hold.
    capacity: usize,
}

impl Shared {
    const fn new(capacity: usize) -> Self {
        Self {
            buffer: VecDeque::new(),
            writers: 1,
            readers: 1,
            capacity,
        }
    }
}

/// Locks the shared buffer, translating a poisoned mutex into an I/O error.
///
/// A poisoned lock means the peer panicked mid-operation; the buffer contents
/// can no longer be trusted, so this is reported as a broken pipe.
fn lock(shared: &Mutex<Shared>) -> io::Result<std::sync::MutexGuard<'_, Shared>> {
    shared
        .lock()
        .map_err(|_err| io::Error::new(io::ErrorKind::BrokenPipe, "pipe buffer was poisoned"))
}

/// The reading end of an in-memory pipe.
pub struct PipeReader {
    shared: Arc<Mutex<Shared>>,
}

impl PipeReader {
    /// Tries to clone the reader. The clone shares the same underlying buffer.
    pub fn try_clone(&self) -> io::Result<Self> {
        let mut guard = lock(&self.shared)?;
        guard.readers += 1;
        drop(guard);

        Ok(Self {
            shared: Arc::clone(&self.shared),
        })
    }

    /// Returns true if no data is buffered and every write end has been closed,
    /// i.e. reads have reached end-of-file.
    pub fn is_at_eof(&self) -> bool {
        lock(&self.shared).is_ok_and(|guard| guard.buffer.is_empty() && guard.writers == 0)
    }
}

impl Clone for PipeReader {
    fn clone(&self) -> Self {
        #[allow(
            clippy::expect_used,
            reason = "Clone cannot report failure; try_clone is the fallible form"
        )]
        self.try_clone().expect("failed to clone pipe reader")
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        if let Ok(mut guard) = lock(&self.shared) {
            guard.readers = guard.readers.saturating_sub(1);
        }
    }
}

impl PipeReader {
    /// Reads buffered bytes into `buf`, taking `&self` so that readers shared
    /// behind an `Arc` can still be read from.
    fn read_shared(&self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let mut guard = lock(&self.shared)?;

        if guard.buffer.is_empty() {
            // Every writer is gone, so no more data can arrive: this is EOF.
            // Otherwise a writer is still live but hasn't produced anything
            // yet. We cannot wait for it, and claiming EOF would silently
            // truncate the stream, so report that the read could not be
            // satisfied.
            let writers = guard.writers;
            drop(guard);

            return if writers == 0 {
                Ok(0)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "in-memory pipe is empty; this platform cannot block for more data",
                ))
            };
        }

        let count = guard.buffer.len().min(buf.len());
        for (slot, byte) in buf.iter_mut().zip(guard.buffer.drain(..count)) {
            *slot = byte;
        }
        drop(guard);

        Ok(count)
    }
}

impl io::Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_shared(buf)
    }
}

impl io::Read for &PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_shared(buf)
    }
}

impl From<PipeReader> for std::process::Stdio {
    /// In-memory pipes have no descriptor to hand to a child process.
    fn from(_reader: PipeReader) -> Self {
        Self::null()
    }
}

/// The writing end of an in-memory pipe.
pub struct PipeWriter {
    shared: Arc<Mutex<Shared>>,
}

impl PipeWriter {
    /// Tries to clone the writer. The clone shares the same underlying buffer.
    pub fn try_clone(&self) -> io::Result<Self> {
        let mut guard = lock(&self.shared)?;
        guard.writers += 1;
        drop(guard);

        Ok(Self {
            shared: Arc::clone(&self.shared),
        })
    }
}

impl Clone for PipeWriter {
    fn clone(&self) -> Self {
        #[allow(
            clippy::expect_used,
            reason = "Clone cannot report failure; try_clone is the fallible form"
        )]
        self.try_clone().expect("failed to clone pipe writer")
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        if let Ok(mut guard) = lock(&self.shared) {
            guard.writers = guard.writers.saturating_sub(1);
        }
    }
}

impl PipeWriter {
    /// Appends `buf` to the shared buffer, taking `&self` so that writers
    /// shared behind an `Arc` can still be written to.
    fn write_shared(&self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let mut guard = lock(&self.shared)?;

        // Nobody is left to read what we write; mirror a real pipe's EPIPE.
        if guard.readers == 0 {
            drop(guard);
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "all read ends of the pipe are closed",
            ));
        }

        let available = guard.capacity.saturating_sub(guard.buffer.len());
        if available == 0 {
            drop(guard);
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "in-memory pipe is full; this platform cannot block for the reader to drain it",
            ));
        }

        let count = available.min(buf.len());
        guard.buffer.extend(&buf[..count]);
        drop(guard);

        Ok(count)
    }
}

impl io::Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_shared(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl io::Write for &PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_shared(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl From<PipeWriter> for std::process::Stdio {
    /// In-memory pipes have no descriptor to hand to a child process.
    fn from(_writer: PipeWriter) -> Self {
        Self::null()
    }
}

/// Creates a new in-memory pipe with the default capacity.
pub fn pipe() -> io::Result<(PipeReader, PipeWriter)> {
    pipe_with_capacity(DEFAULT_CAPACITY)
}

/// Creates a new in-memory pipe that will buffer at most `capacity` bytes.
///
/// # Arguments
///
/// * `capacity` - Maximum number of bytes the pipe may hold at once.
pub fn pipe_with_capacity(capacity: usize) -> io::Result<(PipeReader, PipeWriter)> {
    let shared = Arc::new(Mutex::new(Shared::new(capacity)));

    Ok((
        PipeReader {
            shared: Arc::clone(&shared),
        },
        PipeWriter { shared },
    ))
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    #[test]
    fn round_trips_bytes() -> io::Result<()> {
        let (mut reader, mut writer) = pipe()?;

        writer.write_all(b"hello")?;
        drop(writer);

        let mut s = String::new();
        reader.read_to_string(&mut s)?;
        assert_eq!(s, "hello");

        Ok(())
    }

    #[test]
    fn reports_eof_once_writers_are_gone() -> io::Result<()> {
        let (mut reader, writer) = pipe()?;
        drop(writer);

        let mut buf = [0u8; 4];
        assert_eq!(reader.read(&mut buf)?, 0);
        assert!(reader.is_at_eof());

        Ok(())
    }

    #[test]
    fn reports_would_block_rather_than_premature_eof() -> io::Result<()> {
        // A live writer that hasn't written yet must not look like EOF; that
        // would silently truncate the stream.
        let (mut reader, _writer) = pipe()?;

        let mut buf = [0u8; 4];
        let result = reader.read(&mut buf);
        assert!(
            matches!(&result, Err(e) if e.kind() == io::ErrorKind::WouldBlock),
            "expected WouldBlock, got {result:?}",
        );

        Ok(())
    }

    #[test]
    fn partial_reads_preserve_order() -> io::Result<()> {
        let (mut reader, mut writer) = pipe()?;

        writer.write_all(b"abcdef")?;
        drop(writer);

        let mut buf = [0u8; 2];
        assert_eq!(reader.read(&mut buf)?, 2);
        assert_eq!(&buf, b"ab");
        assert_eq!(reader.read(&mut buf)?, 2);
        assert_eq!(&buf, b"cd");
        assert_eq!(reader.read(&mut buf)?, 2);
        assert_eq!(&buf, b"ef");
        assert_eq!(reader.read(&mut buf)?, 0);

        Ok(())
    }

    #[test]
    fn overflowing_capacity_breaks_the_pipe() -> io::Result<()> {
        let (_reader, mut writer) = pipe_with_capacity(4)?;

        assert_eq!(writer.write(b"abcd")?, 4);

        let result = writer.write(b"e");
        assert!(
            matches!(&result, Err(e) if e.kind() == io::ErrorKind::BrokenPipe),
            "expected BrokenPipe, got {result:?}",
        );

        Ok(())
    }

    #[test]
    fn short_writes_when_capacity_is_partially_used() -> io::Result<()> {
        let (_reader, mut writer) = pipe_with_capacity(4)?;

        // Only part of the payload fits; report a short write rather than
        // failing outright, matching how a real pipe behaves.
        assert_eq!(writer.write(b"abcdef")?, 4);

        Ok(())
    }

    #[test]
    fn writing_with_no_readers_breaks_the_pipe() -> io::Result<()> {
        let (reader, mut writer) = pipe()?;
        drop(reader);

        let result = writer.write(b"x");
        assert!(
            matches!(&result, Err(e) if e.kind() == io::ErrorKind::BrokenPipe),
            "expected BrokenPipe, got {result:?}",
        );

        Ok(())
    }

    #[test]
    fn draining_frees_capacity_for_later_writes() -> io::Result<()> {
        let (mut reader, mut writer) = pipe_with_capacity(4)?;

        assert_eq!(writer.write(b"abcd")?, 4);

        let mut buf = [0u8; 4];
        assert_eq!(reader.read(&mut buf)?, 4);

        // The buffer is empty again, so the next write has room.
        assert_eq!(writer.write(b"efgh")?, 4);

        Ok(())
    }

    #[test]
    fn clones_share_the_same_buffer() -> io::Result<()> {
        let (mut reader, mut writer) = pipe()?;
        let mut second_writer = writer.try_clone()?;

        writer.write_all(b"one ")?;
        second_writer.write_all(b"two")?;
        drop(writer);

        // One write end remains open, so this is not yet EOF.
        assert!(!reader.is_at_eof());
        drop(second_writer);

        let mut s = String::new();
        reader.read_to_string(&mut s)?;
        assert_eq!(s, "one two");

        Ok(())
    }
}
