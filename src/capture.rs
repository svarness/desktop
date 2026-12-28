use anyhow::{Result, ensure};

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
