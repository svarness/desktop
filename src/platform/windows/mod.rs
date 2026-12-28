mod capture;
mod input;

use anyhow::{Context, Result, ensure};
use tokio::sync::watch;
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    },
    core::BOOL,
};

use crate::{Access, Frame, Monitor, input::Held};
use capture::Capture;
pub(crate) use input::Controller;

// HMONITOR is an opaque identifier, not a resource owned by the caller.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Display {
    handle: isize,
    rect: RECT,
}

impl Display {
    fn monitor(self, index: usize) -> Monitor {
        let r = self.rect;
        let size = (r.right - r.left, r.bottom - r.top);
        Monitor {
            index,
            origin: Some((r.left, r.top)),
            logical: size,
            pixels: (size.0 as usize, size.1 as usize),
        }
    }
}

fn displays() -> Result<Vec<Display>> {
    unsafe extern "system" fn collect(
        handle: HMONITOR,
        _: HDC,
        rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: EnumDisplayMonitors calls us synchronously with the stack-owned
        // vector below and a valid monitor rectangle for the duration of this call.
        unsafe {
            let found = &mut *(data.0 as *mut Vec<Display>);
            found.push(Display {
                handle: handle.0 as isize,
                rect: *rect,
            });
        }
        BOOL(1)
    }

    let mut found: Vec<Display> = Vec::new();
    // No await while the calling thread is DPI-aware. Restore its context even
    // when enumeration fails; do not change a library consumer's process defaults.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        ensure!(
            !previous.0.is_null(),
            "could not enable per-monitor DPI awareness"
        );
        let result = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(std::ptr::from_mut(&mut found) as isize),
        )
        .ok();
        let _ = SetThreadDpiAwarenessContext(previous);
        result.context("enumerating Windows displays")?;
    }
    found.retain(|d| d.rect.right > d.rect.left && d.rect.bottom > d.rect.top);
    found.sort_by_key(|d| (d.rect.left, d.rect.top, d.handle));
    ensure!(!found.is_empty(), "no active Windows displays");
    Ok(found)
}

pub(crate) struct Backend {
    displays: Vec<Display>,
    captures: Vec<Capture>,
    lifetime: watch::Sender<bool>,
}

impl Backend {
    pub(crate) async fn open(access: Access) -> Result<Self> {
        let displays = if access.screen {
            displays()?
        } else {
            Vec::new()
        };
        let mut captures = Vec::with_capacity(displays.len());
        for (index, display) in displays.iter().enumerate() {
            captures.push(Capture::open(display.handle, display.monitor(index).pixels).await?);
        }
        Ok(Self {
            displays,
            captures,
            lifetime: watch::channel(false).0,
        })
    }

    pub(crate) fn closed(&self) -> impl Future<Output = ()> + use<> {
        let mut rx = self.lifetime.subscribe();
        async move {
            let _ = rx.wait_for(|ended| *ended).await;
        }
    }

    pub(crate) fn ensure_open(&self) -> Result<()> {
        ensure!(!*self.lifetime.borrow(), "Windows session closed");
        Ok(())
    }

    pub(crate) fn monitors(&self) -> impl ExactSizeIterator<Item = Monitor> + '_ {
        self.displays
            .iter()
            .enumerate()
            .map(|(i, display)| display.monitor(i))
    }

    pub(crate) fn monitor(&self, index: usize) -> Result<Monitor> {
        self.displays
            .get(index)
            .map(|d| d.monitor(index))
            .with_context(|| format!("monitor {index} not in this session"))
    }

    pub(crate) fn validate(&self, index: usize) -> Result<()> {
        self.monitor(index)?;
        self.ensure_open()?;
        if self.displays != displays()? {
            self.lifetime.send_replace(true);
            anyhow::bail!("display layout changed; reopen the session");
        }
        Ok(())
    }

    pub(crate) fn inspect<T>(&self, index: usize, read: impl FnOnce(Frame<'_>) -> T) -> Result<T> {
        self.validate(index)?;
        self.captures[index].inspect(read)
    }

    pub(crate) fn controller(&self) -> &Controller {
        &Controller
    }

    pub(crate) async fn close(&mut self) -> Result<()> {
        self.captures.clear();
        self.lifetime.send_replace(true);
        Ok(())
    }

    pub(crate) fn abandon(&mut self, held: Vec<Held>) {
        for input in held.into_iter().rev() {
            let _ = Controller::emit(input, false);
        }
    }
}
