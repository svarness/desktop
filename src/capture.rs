use std::os::fd::{AsRawFd, OwnedFd};

use anyhow::{Context, Result, bail, ensure};
use ashpd::desktop::screencast::Stream;
use gst::prelude::*;
use gst_video::prelude::*;

/// An RGBA frame borrowed for the duration of `Desktop::inspect`.
pub struct Frame<'a> {
    pub rgba: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Frame<'_> {
    /// Encode visible pixels only, excluding any padding at the end of rows.
    pub fn png(&self) -> Result<Vec<u8>> {
        ensure!(
            self.width > 0
                && self.height > 0
                && self.width <= self.stride / 4
                && self.height <= self.rgba.len() / self.stride,
            "invalid RGBA frame layout"
        );
        let mut bytes = Vec::new();
        let mut encoder =
            png::Encoder::new(&mut bytes, self.width.try_into()?, self.height.try_into()?);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        let mut rows = writer.stream_writer()?;
        for row in self.rgba.chunks_exact(self.stride).take(self.height) {
            std::io::Write::write_all(&mut rows, &row[..self.width * 4])?;
        }
        rows.finish()?;
        writer.finish()?;
        Ok(bytes)
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_round_trip_excludes_row_padding() -> Result<()> {
        let frame = Frame {
            width: 1,
            height: 2,
            stride: 8,
            rgba: &[255, 0, 0, 255, 9, 9, 9, 9, 0, 0, 255, 255, 9, 9, 9, 9],
        };
        let mut reader = png::Decoder::new(std::io::Cursor::new(frame.png()?)).read_info()?;
        let mut pixels = [0; 8];
        let info = reader.next_frame(&mut pixels)?;
        assert_eq!((info.width, info.height), (1, 2));
        assert_eq!(pixels, [255, 0, 0, 255, 0, 0, 255, 255]);
        Ok(())
    }
}
