//! Pipes for Unix platforms, backed by the operating system.

pub use std::io::{PipeReader, PipeWriter};

/// Creates a new anonymous pipe.
pub fn pipe() -> std::io::Result<(PipeReader, PipeWriter)> {
    std::io::pipe()
}
