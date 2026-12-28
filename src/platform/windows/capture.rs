use std::{sync::mpsc, time::Duration};

use anyhow::{Result, bail, ensure};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::DirectXPixelFormat,
        SizeInt32,
    },
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Graphics::{
            Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D},
            Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        },
        System::WinRT::{
            Direct3D11::IDirect3DDxgiInterfaceAccess, RO_INIT_MULTITHREADED,
            RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
        },
    },
    core::{IInspectable, Interface},
};
use windows_capture::{
    d3d11::{create_d3d_device, create_direct3d_device},
    frame::Frame,
    graphics_capture_api::GraphicsCaptureApi,
    monitor::Monitor,
    settings::{ColorFormat, GraphicsCaptureItemType},
};

// No session, dispatcher or capture thread survives an inspection.
pub(super) struct Capture {
    handle: isize,
    pixels: (usize, usize),
}

impl Capture {
    pub(super) async fn open(handle: isize, pixels: (usize, usize)) -> Result<Self> {
        ensure!(
            handle != 0 && pixels.0 > 0 && pixels.1 > 0,
            "invalid monitor"
        );
        let _apartment = apartment()?;
        ensure!(
            GraphicsCaptureApi::is_cursor_settings_supported()?,
            "capture without the cursor requires Windows Graphics Capture on Windows 10 2004 or later"
        );
        let capture = Self { handle, pixels };
        capture.item()?;
        Ok(capture)
    }

    fn item(&self) -> Result<(GraphicsCaptureItem, SizeInt32)> {
        let monitor = Monitor::from_raw_hmonitor(self.handle as *mut _);
        let target: GraphicsCaptureItemType = monitor.try_into()?;
        let GraphicsCaptureItemType::Monitor((item, _)) = target else {
            bail!("expected a monitor capture item");
        };
        let size = item.Size()?;
        ensure!(
            (size.Width as usize, size.Height as usize) == self.pixels,
            "monitor resized; reopen the session"
        );
        Ok((item, size))
    }

    pub(super) fn inspect<T>(&self, read: impl FnOnce(crate::Frame<'_>) -> T) -> Result<T> {
        let _apartment = apartment()?;
        let (item, size) = self.item()?;
        let (device, context) = create_d3d_device()?;
        let direct3d = create_direct3d_device(&device)?;
        // WGC's free-threaded pool needs no message pump. A new pool gives us a
        // fresh first frame even when the desktop hasn't changed since the last call.
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &direct3d,
            DirectXPixelFormat::R8G8B8A8UIntNormalized,
            1,
            size,
        )?;
        let _close_pool = Cleanup(|| pool.Close());
        let session = pool.CreateCaptureSession(&item)?;
        let _close_session = Cleanup(|| session.Close());
        session.SetIsCursorCaptureEnabled(false)?;
        let frame = first_frame(&item, &pool, &session)?;
        let _return_frame = Cleanup(|| frame.Close());
        ensure!(
            frame.ContentSize()? == size,
            "monitor resized; reopen the session"
        );

        let surface = frame.Surface()?;
        let access = surface.cast::<IDirect3DDxgiInterfaceAccess>()?;
        // The pool was created on this device. Keep the frame and surface alive
        // while windows-capture maps a staging copy of their D3D11 texture.
        let texture = unsafe { access.GetInterface::<ID3D11Texture2D>()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let (width, height) = self.pixels;
        ensure!(
            (desc.Width as usize, desc.Height as usize) == self.pixels
                && desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM,
            "unexpected monitor capture texture"
        );
        let mut frame = Frame::new(
            frame.clone(),
            &device,
            surface,
            texture,
            &context,
            desc,
            ColorFormat::Rgba8,
            None,
        );
        let mut buffer = frame.buffer()?;
        let stride = buffer.row_pitch() as usize;
        let rgba = buffer.as_raw_buffer();
        ensure!(
            width <= stride / 4 && height <= rgba.len() / stride,
            "invalid RGBA frame layout"
        );
        Ok(read(crate::Frame {
            rgba,
            stride,
            width,
            height,
        }))
    }
}

fn first_frame(
    item: &GraphicsCaptureItem,
    pool: &Direct3D11CaptureFramePool,
    session: &GraphicsCaptureSession,
) -> Result<Direct3D11CaptureFrame> {
    enum Event {
        Arrived,
        Closed,
    }
    // Never block WGC callbacks, including during teardown after a timeout.
    let (tx, rx) = mpsc::sync_channel(1);
    let closed = tx.clone();
    let token = item.Closed(
        &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            let _ = closed.try_send(Event::Closed);
            Ok(())
        }),
    )?;
    let _remove_closed = Cleanup(|| item.RemoveClosed(token));
    let token = pool.FrameArrived(
        &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
            let _ = tx.try_send(Event::Arrived);
            Ok(())
        }),
    )?;
    let _remove_arrived = Cleanup(|| pool.RemoveFrameArrived(token));
    session.StartCapture()?;
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Event::Arrived) => Ok(pool.TryGetNextFrame()?),
        Ok(Event::Closed) => bail!("monitor capture closed; reopen the session"),
        Err(mpsc::RecvTimeoutError::Timeout) => bail!("no monitor frame within 10s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => bail!("monitor capture disconnected"),
    }
}

struct Cleanup<F: Fn() -> windows::core::Result<()>>(F);

impl<F: Fn() -> windows::core::Result<()>> Drop for Cleanup<F> {
    fn drop(&mut self) {
        let _ = (self.0)();
    }
}

fn apartment() -> Result<impl Drop> {
    // Respect an existing STA. Both callers stay on the initializing thread
    // until the guard is dropped, including on error or panic.
    unsafe {
        if let Err(error) = RoInitialize(RO_INIT_MULTITHREADED) {
            if error.code() != RPC_E_CHANGED_MODE {
                return Err(error.into());
            }
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
    }
    Ok(Cleanup(|| {
        unsafe { RoUninitialize() };
        Ok(())
    }))
}
