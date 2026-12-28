//! Select exactly one implementation. Shared code only deals in monitor-local
//! logical positions, RGBA frames, physical keys and button transitions.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::{Backend, Controller};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{Backend, Controller};

#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("desktop currently supports Linux (Wayland) and Windows");
