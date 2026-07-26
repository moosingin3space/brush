//! Async pipe reading utilities for Unix.
//!
//! An ordinary pipe here is a real file descriptor, and tokio can wait on one
//! directly, so that is the path taken whenever the reader has an fd to give.
//!
//! A [`Pipes`](crate::caps::Pipes) implementation is free to hand back
//! something the kernel knows nothing about -- an embedder that virtualizes the
//! shell's plumbing supplies a `Stream` rather than a descriptor. Those fall
//! back to the portable yield-and-retry loop, the same one non-Unix targets
//! use.

use std::io::{self, Read as _};
use tokio::net::unix::pipe;

use crate::openfiles::OpenFile;

pub(crate) enum AsyncPipeReader {
    /// A real descriptor, waited on by the reactor.
    Fd(pipe::Receiver),
    /// A reader with no descriptor, polled by yielding between attempts.
    Polled(Option<OpenFile>),
}

impl AsyncPipeReader {
    pub(crate) fn new(reader: OpenFile) -> io::Result<Self> {
        // Duplicated from a *borrow* rather than by consuming `reader`, so that
        // a reader with no descriptor is still available to fall back on. The
        // dup is what makes the result independent of `reader` being dropped.
        let duplicated = reader
            .try_borrow_as_fd()
            .ok()
            .map(|fd| fd.try_clone_to_owned());

        match duplicated {
            // Only a descriptor the reactor can own is worth taking; registering
            // it is what lets this wait rather than spin.
            Some(Ok(fd)) => Ok(Self::Fd(pipe::Receiver::from_file(std::fs::File::from(fd))?)),
            Some(Err(e)) => Err(e),
            None => Ok(Self::Polled(Some(reader))),
        }
    }

    pub(crate) async fn read_to_string(&mut self) -> io::Result<String> {
        match self {
            Self::Fd(receiver) => {
                use tokio::io::AsyncReadExt as _;
                let mut s = String::new();
                receiver.read_to_string(&mut s).await?;
                Ok(s)
            }

            Self::Polled(slot) => {
                let Some(mut reader) = slot.take() else {
                    return Ok(String::new());
                };

                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];

                loop {
                    match reader.read(&mut chunk) {
                        // End of file: every writer has closed.
                        Ok(0) => break,
                        Ok(count) => buf.extend_from_slice(&chunk[..count]),
                        // Nothing buffered yet, but a writer is still live.
                        // Hand control back to the executor so it can run:
                        // command substitution spawns its writer and then reads
                        // immediately, so on a single-threaded runtime this
                        // yield is the only thing that lets the writer proceed.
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
    }
}
