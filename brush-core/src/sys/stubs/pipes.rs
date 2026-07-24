//! Pipes for platforms with no native pipe primitive.
//!
//! These targets have nothing to wrap, so the portable in-memory
//! implementation stands in. See [`crate::sys::mempipe`] for the semantics it
//! provides and how they differ from an operating-system pipe.

pub use crate::sys::mempipe::{DEFAULT_CAPACITY, PipeReader, PipeWriter, pipe, pipe_with_capacity};
