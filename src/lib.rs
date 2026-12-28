//! Desktop automation. Coordinates are local to a captured monitor, in screenshot pixels.
//! Keep one Desktop for a sequence and call close when done.
mod capture;
mod input;
mod keyboard;
mod platform;

use anyhow::{Result, ensure};
pub use capture::Frame;
pub use input::Button;
use platform::Backend;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default)]
pub struct Access {
    pub screen: bool,
    pub pointer: bool,
    pub keyboard: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Monitor {
    pub index: usize,
    pub origin: Option<(i32, i32)>,
    pub logical: (i32, i32),
    pub pixels: (usize, usize),
}

impl Monitor {
    /// Absolute pointer events use the stream's logical space, not the global origin.
    pub fn logical_position(&self, x: usize, y: usize) -> Result<(f64, f64)> {
        let (w, h) = self.pixels;
        ensure!(
            x < w && y < h,
            "pixel ({x}, {y}) outside monitor {} ({w} × {h})",
            self.index
        );
        ensure!(
            self.logical.0 > 0 && self.logical.1 > 0,
            "invalid logical dimensions"
        );
        let axis = |p: usize, n: usize, logical: i32| (p as f64 + 0.5) * logical as f64 / n as f64;
        Ok((axis(x, w, self.logical.0), axis(y, h, self.logical.1)))
    }
}

pub struct Desktop {
    backend: Backend,
    access: Access,
    held: Vec<input::Held>,
}

impl Desktop {
    /// Open a session with only the requested capabilities. Input defaults to off.
    pub async fn open(access: Access) -> Result<Self> {
        ensure!(
            access.screen || access.pointer || access.keyboard,
            "no access requested"
        );
        let backend = Backend::open(access).await?;
        Ok(Self {
            backend,
            access,
            held: Vec::new(),
        })
    }

    /// Resolves when the platform ends the session. Can run alongside an action.
    pub fn closed(&self) -> impl Future<Output = ()> + use<> {
        self.backend.closed()
    }

    pub fn monitors(&self) -> impl ExactSizeIterator<Item = Monitor> + '_ {
        self.backend.monitors()
    }

    /// Inspect one frame, borrowing its pixels only for the duration of the callback.
    pub fn inspect<T>(&self, index: usize, read: impl FnOnce(Frame<'_>) -> T) -> Result<T> {
        self.backend.inspect(index, read)
    }

    pub fn screenshot(&self, index: usize) -> Result<Vec<u8>> {
        self.inspect(index, |frame| frame.png())?
    }

    /// Release any outstanding input and close the session, even after an interrupted action.
    pub async fn close(mut self) -> Result<()> {
        let released = self.release_all().await;
        let closed = self.backend.close().await;
        released.and(closed)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.backend.abandon(std::mem::take(&mut self.held));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_local_bounded_and_scaled_per_axis() {
        let monitor = Monitor {
            index: 1,
            origin: Some((1920, -10)),
            logical: (1694, 1129),
            pixels: (2880, 1920),
        };
        let (x, y) = monitor.logical_position(1525, 974).unwrap();
        assert!((x - 897.29).abs() < 0.01 && (y - 573.03).abs() < 0.01);
        assert!(monitor.logical_position(2880, 0).is_err());
        assert!(monitor.logical_position(0, 1920).is_err());
        assert_eq!(
            Monitor {
                pixels: (1694, 1129),
                ..monitor
            }
            .logical_position(0, 0)
            .unwrap(),
            (0.5, 0.5)
        );
    }
}
