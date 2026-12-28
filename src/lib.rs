//! User-authorized Wayland automation. Coordinates are local to a captured monitor,
//! in screenshot pixels. Keep one `Desktop` for a sequence and call `close` when done.
mod capture;
mod input;
mod keyboard;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use ashpd::desktop::{
    Session,
    remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions},
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream},
};
use futures_util::StreamExt;
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use capture::Capture;
pub use capture::Frame;
pub use input::Button;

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

struct Feed {
    monitor: Monitor,
    node: u32,
    capture: Capture,
}

enum Portal {
    View(Session<Screencast>),
    Control(RemoteDesktop, Session<RemoteDesktop>),
}

impl Portal {
    async fn start(&self, cast: &Screencast, access: Access) -> Result<Vec<Stream>> {
        let options = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(true)
            .set_cursor_mode(CursorMode::HIDDEN);
        match self {
            Self::View(session) => {
                cast.select_sources(session, options).await?.response()?;
                let grant = cast
                    .start(session, None, Default::default())
                    .await?
                    .response()?;
                Ok(grant.streams().to_vec())
            }
            Self::Control(remote, session) => {
                let mut devices = DeviceType::empty();
                devices.set(DeviceType::POINTER, access.pointer);
                devices.set(DeviceType::KEYBOARD, access.keyboard);
                remote
                    .select_devices(
                        session,
                        SelectDevicesOptions::default().set_devices(devices),
                    )
                    .await?
                    .response()?;
                if access.screen {
                    cast.select_sources(session, options).await?.response()?;
                }
                let grant = remote
                    .start(session, None, Default::default())
                    .await?
                    .response()?;
                ensure!(
                    grant.devices().contains(devices),
                    "requested input access was not granted"
                );
                Ok(grant.streams().to_vec())
            }
        }
    }

    // Subscribe before Start. The first change signals readiness; dropping the
    // sender signals revocation or disconnection, including while stdin is idle.
    async fn watch_session(self: Arc<Self>, tx: watch::Sender<()>) -> ashpd::Result<()> {
        let mut events = match &*self {
            Self::View(session) => session.receive_closed().await?.boxed(),
            Self::Control(_, session) => session.receive_closed().await?.boxed(),
        };
        tx.send_replace(());
        tokio::select! {
            _ = events.next() => (),
            _ = tx.closed() => (),
        }
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        timeout(Duration::from_secs(2), async {
            match self {
                Self::View(session) => session.close().await,
                Self::Control(_, session) => session.close().await,
            }
        })
        .await
        .context("portal session close timed out")??;
        Ok(())
    }
}

pub struct Desktop {
    portal: Option<Arc<Portal>>,
    lifetime: watch::Receiver<()>,
    access: Access,
    feeds: Vec<Feed>,
    held: Vec<input::Held>,
}

impl Desktop {
    /// Request a fresh, non-persistent portal grant. No input devices are requested for view-only access.
    pub async fn open(access: Access) -> Result<Self> {
        ensure!(
            access.screen || access.pointer || access.keyboard,
            "no access requested"
        );
        if access.screen {
            gst::init()?;
        }
        let cast = Screencast::new().await?;
        let portal = if access.pointer || access.keyboard {
            let remote = RemoteDesktop::new().await?;
            let session = remote.create_session(Default::default()).await?;
            Portal::Control(remote, session)
        } else {
            Portal::View(cast.create_session(Default::default()).await?)
        };
        let portal = Arc::new(portal);
        let (tx, lifetime) = watch::channel(());
        let watcher = tokio::spawn(portal.clone().watch_session(tx));
        let mut desktop = Self {
            portal: Some(portal),
            lifetime,
            access,
            feeds: Vec::new(),
            held: Vec::new(),
        };
        let result = async {
            if desktop.lifetime.changed().await.is_err() {
                watcher.await??;
                anyhow::bail!("portal closed before startup");
            }
            tokio::select! {
                biased;
                _ = desktop.closed() => anyhow::bail!("portal closed during startup"),
                result = desktop.connect(&cast) => result,
            }
        }
        .await;
        if let Err(error) = result {
            let _ = desktop.close().await;
            return Err(error);
        }
        Ok(desktop)
    }

    /// Resolves when the portal ends the session. Can run alongside an action.
    pub fn closed(&self) -> impl Future<Output = ()> + use<> {
        let mut lifetime = self.lifetime.clone();
        async move {
            let _ = lifetime.changed().await;
        }
    }

    fn ensure_open(&self) -> Result<()> {
        ensure!(self.lifetime.has_changed().is_ok(), "portal session closed");
        Ok(())
    }

    async fn connect(&mut self, cast: &Screencast) -> Result<()> {
        let portal = self.portal.as_deref().unwrap();
        let mut streams = portal.start(cast, self.access).await?;
        if !self.access.screen {
            return Ok(());
        }
        ensure!(!streams.is_empty(), "no monitor stream granted");
        streams.sort_by_key(Stream::position);
        for (index, stream) in streams.iter().enumerate() {
            let logical = stream.size().context("missing monitor size")?;
            let fd = match portal {
                Portal::View(s) => cast.open_pipe_wire_remote(s, Default::default()).await?,
                Portal::Control(_, s) => cast.open_pipe_wire_remote(s, Default::default()).await?,
            };
            let capture = Capture::open(stream, fd)?;
            let pixels = timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(size) = capture.latest(|frame| (frame.width, frame.height))? {
                        return Ok::<_, anyhow::Error>(size);
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .with_context(|| format!("monitor {index}: no frame within 10s"))??;
            self.feeds.push(Feed {
                monitor: Monitor {
                    index,
                    logical,
                    origin: stream.position(),
                    pixels,
                },
                node: stream.pipe_wire_node_id(),
                capture,
            });
        }
        Ok(())
    }

    pub fn monitors(&self) -> impl ExactSizeIterator<Item = Monitor> + '_ {
        self.feeds.iter().map(|feed| feed.monitor)
    }

    fn feed(&self, index: usize) -> Result<&Feed> {
        self.ensure_open()?;
        self.feeds
            .get(index)
            .with_context(|| format!("monitor {index} not in this session"))
    }

    /// Inspect the latest frame, including on a desktop that has stopped repainting.
    pub fn inspect<T>(&self, index: usize, read: impl FnOnce(Frame<'_>) -> T) -> Result<T> {
        let feed = self.feed(index)?;
        feed.capture
            .latest(|frame| {
                ensure!(
                    (frame.width, frame.height) == feed.monitor.pixels,
                    "monitor resized; reopen the session"
                );
                Ok(read(frame))
            })?
            .context("no frame available")?
    }

    pub fn screenshot(&self, index: usize) -> Result<Vec<u8>> {
        self.inspect(index, |frame| frame.png())?
    }

    /// Release any outstanding input and close the portal, even after an interrupted action.
    pub async fn close(mut self) -> Result<()> {
        let released = self.release_all().await;
        self.feeds.clear();
        let closed = self.portal.as_ref().unwrap().close().await;
        self.portal.take();
        released.and(closed)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(portal) = self.portal.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let mut held = std::mem::take(&mut self.held);
            runtime.spawn(async move {
                let _ = input::release(&portal, &mut held).await;
                let _ = portal.close().await;
            });
        }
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
