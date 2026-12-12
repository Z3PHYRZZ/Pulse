// language: Rust, file: wmi.rs, target: Windows 11 x64/ARM64, edition 2021
//!
//! Thin wrapper around the `wmi` crate so the rest of the engine never depends
//! on it directly.
//!
//! WMI connections are COM objects: they must be created and used on the same
//! thread, and they are `!Send`. Callers that need WMI off the UI thread use a
//! dedicated worker thread that holds its own connection (see
//! `collectors::thermal`).

use anyhow::{Context, Result};

/// Open a WMI connection to the given namespace, e.g. `ROOT\WMI`.
pub fn connection(namespace: &str) -> Result<wmi::WMIConnection> {
    wmi::WMIConnection::with_namespace_path(namespace)
        .with_context(|| format!("WMI connect to {namespace}"))
}
