use crate::Frame;
use std::os::fd::{AsRawFd, OwnedFd};

use anyhow::{Context, Result, bail, ensure};
use ashpd::desktop::screencast::Stream;
use gst::prelude::*;
use gst_video::prelude::*;

pub(crate) struct Capture {
    pipeline: gst::Pipeline,
    sink: gst_app::AppSink,
    _remote: OwnedFd,
}

impl Capture {
    pub fn open(stream: &Stream, remote: OwnedFd) -> Result<Self> {
        let source = gst::ElementFactory::make("pipewiresrc")
            .property("fd", remote.as_raw_fd())
            .build()?;
        if let Some(serial) = stream.pipewire_serial() {
            source.set_property("target-object", serial.to_string());
        } else {
            source.set_property("path", stream.pipe_wire_node_id().to_string());
        }
        let convert = gst::ElementFactory::make("videoconvert").build()?;
        let caps = gst_video::VideoCapsBuilder::new()
            .format(gst_video::VideoFormat::Rgba)
            .build();
        let sink = gst_app::AppSink::builder()
            .caps(&caps)
            .max_buffers(1)
            .enable_last_sample(true)
            .wait_on_eos(false)
            .drop(true)
            .sync(false)
            .build();
        let pipeline = gst::Pipeline::new();
        let elements = [&source, &convert, sink.upcast_ref()];
        pipeline.add_many(elements)?;
        gst::Element::link_many(elements)?;
        let capture = Self {
            pipeline,
            sink,
            _remote: remote,
        };
        capture.pipeline.set_state(gst::State::Playing)?;
        Ok(capture)
    }

    pub fn latest<T>(&self, inspect: impl FnOnce(Frame<'_>) -> T) -> Result<Option<T>> {
        if let Some(msg) = self
            .pipeline
            .bus()
            .unwrap()
            .pop_filtered(&[gst::MessageType::Error])
            && let gst::MessageView::Error(error) = msg.view()
        {
            bail!("capture: {} ({:?})", error.error(), error.debug());
        }
        // Static Wayland desktops may not deliver another buffer until something changes.
        ensure!(!self.sink.is_eos(), "capture stream ended");
        let Some(sample) = self.sink.property::<Option<gst::Sample>>("last-sample") else {
            return Ok(None);
        };
        let info = gst_video::VideoInfo::from_caps(sample.caps().context("missing caps")?)?;
        let buffer = sample.buffer().context("missing video buffer")?;
        let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info)?;
        let image = Frame {
            rgba: frame.plane_data(0)?,
            stride: usize::try_from(frame.plane_stride()[0])?,
            width: frame.width() as usize,
            height: frame.height() as usize,
        };
        ensure!(
            image.stride >= image.width * 4 && image.rgba.len() >= image.stride * image.height,
            "invalid RGBA frame layout"
        );
        Ok(Some(inspect(image)))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}
