//! Async pipe reading utilities for platforms without native pipes.
//!
//! The pipes on these platforms are in-memory buffers that cannot block; a read
//! issued before the writer has produced anything reports
//! [`std::io::ErrorKind::WouldBlock`] rather than a premature end-of-file. This
//! wrapper is the async counterpart: because it runs in an async context it
//! *can* wait, so it yields to the executor and retries, letting the writing
//! task make progress in between.
//!
//! This matters for command substitution, which spawns the writing task and
//! then immediately begins reading — the reader is polled first, before the
//! writer has had a chance to run.

use std::io::{self, Read as _};

use crate::sys;

pub(crate) struct AsyncPipeReader {
    inner: Option<sys::pipes::PipeReader>,
}

impl AsyncPipeReader {
    pub(crate) fn new(reader: sys::pipes::PipeReader) -> io::Result<Self> {
        Ok(Self {
            inner: Some(reader),
        })
    }

    pub(crate) async fn read_to_string(&mut self) -> io::Result<String> {
        let Some(mut reader) = self.inner.take() else {
            return Ok(String::new());
        };

        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];

        loop {
            match reader.read(&mut chunk) {
                // End of file: every writer has closed.
                Ok(0) => break,
                Ok(count) => buf.extend_from_slice(&chunk[..count]),
                // No data buffered yet, but a writer is still live. Hand
                // control back to the executor so it can run; then retry.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    tokio::task::yield_now().await;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e),
            }
        }

        String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}
