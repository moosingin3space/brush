//! Environment variable retrieval for WebAssembly targets.
//!
//! The two wasm targets differ here, so the generic stub is right for only one
//! of them. A WASI host supplies an environment through `environ_get`, which
//! `std::env::vars()` reads; `wasm32-unknown-unknown` has no host environment
//! to read at all.
//!
//! This module is compiled only for `target_family = "wasm"`, so the cfgs
//! below distinguish the two wasm targets rather than wasm from anything else.

/// Retrieves environment variables from the host process.
///
/// On WASI this is a direct passthrough to [`std::env::vars()`], as it is on
/// Unix. Nothing is inherited that the host did not grant: a WASI guest sees
/// only the environment its embedder chose to pass, so the shell reading it is
/// the guest honoring that grant, not reaching around it.
#[cfg(not(target_os = "unknown"))]
pub(crate) fn get_host_env_vars() -> impl Iterator<Item = (String, String)> {
    std::env::vars()
}

/// Retrieves environment variables from the host process.
///
/// `wasm32-unknown-unknown` has no host environment, so the stub's empty
/// iterator is the honest answer. `std::env::vars()` would also come back
/// empty there, but saying so explicitly keeps the reason visible.
#[cfg(target_os = "unknown")]
pub(crate) use crate::sys::stubs::env::get_host_env_vars;
