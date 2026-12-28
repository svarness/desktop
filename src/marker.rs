use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub pixel: (usize, usize),
    pub frame: (usize, usize),
}

impl Hit {
    // NotifyPointerMotionAbsolute takes stream-local coordinates, not desktop coordinates.
    pub fn logical(self, size: (i32, i32)) -> Result<(f64, f64)> {
        ensure!(size.0 > 0 && size.1 > 0, "invalid portal size: {size:?}");
        let axis = |pixel: usize, extent: usize, logical: i32| {
            (pixel as f64 + 0.5) * logical as f64 / extent as f64
        };
        Ok((
            axis(self.pixel.0, self.frame.0, size.0),
            axis(self.pixel.1, self.frame.1, size.1),
        ))
    }
}

pub struct Image<'a> {
    pub rgba: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Image<'_> {
    fn rgb(&self, x: usize, y: usize) -> [u8; 3] {
        let i = y * self.stride + 4 * x;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }

    // Look for the solid pink square with cyan on all four sides, at any scale.
    pub fn locate(&self) -> Option<Hit> {
        let pink = |x, y| matches!(self.rgb(x, y), [190..=255, 0..=90, 155..=255]);
        for y in (0..self.height).step_by(8) {
            let mut x = 0;
            while x < self.width {
                if !pink(x, y) {
                    x += 1;
                    continue;
                }
                let left = x;
                while x < self.width && pink(x, y) {
                    x += 1;
                }
                let width = x - left;
                if width < 24 {
                    continue;
                }
                let cx = left + width / 2;
                let mut top = y;
                let mut bottom = y + 1;
                while top > 0 && pink(cx, top - 1) {
                    top -= 1;
                }
                while bottom < self.height && pink(cx, bottom) {
                    bottom += 1;
                }
                if (bottom - top).abs_diff(width) > width / 10 {
                    continue;
                }
                let cy = (top + bottom) / 2;
                let d = width * 3 / 4;
                if cx < d || cy < d || cx + d >= self.width || cy + d >= self.height {
                    continue;
                }
                let cyan = |x, y| matches!(self.rgb(x, y), [0..=90, 155..=255, 165..=255]);
                if cyan(cx - d, cy) && cyan(cx + d, cy) && cyan(cx, cy - d) && cyan(cx, cy + d) {
                    return Some(Hit {
                        pixel: (cx, cy),
                        frame: (self.width, self.height),
                    });
                }
            }
        }
        None
    }

    pub fn turned_green(&self, hit: Hit) -> bool {
        hit.frame == (self.width, self.height)
            && matches!(
                self.rgb(hit.pixel.0, hit.pixel.1),
                [0..=100, 160..=255, 0..=120]
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_stream_on_offset_monitor() {
        let hit = Hit {
            pixel: (1440, 960),
            frame: (2880, 1920),
        };
        let (x, y) = hit.logical((1695, 1130)).unwrap();
        assert!((x - 847.5).abs() < 0.5 && (y - 565.0).abs() < 0.5);
        assert!(hit.logical((0, 1130)).is_err());
    }

    #[test]
    fn finds_only_bordered_target_and_checks_transition() {
        let stride = 300 * 4 + 16;
        let mut data = vec![0; stride * 220];
        let hit = Hit {
            pixel: (180, 110),
            frame: (300, 220),
        };
        for (radius, color, expected) in [
            (32, [255, 0, 200], None),
            (60, [0, 230, 255], None),
            (32, [255, 0, 200], Some(hit)),
            (32, [0, 240, 60], None),
        ] {
            for y in 110 - radius..110 + radius {
                for x in 180 - radius..180 + radius {
                    let i = y * stride + x * 4;
                    data[i..i + 3].copy_from_slice(&color);
                }
            }
            let frame = Image {
                rgba: &data,
                stride,
                width: 300,
                height: 220,
            };
            assert_eq!(frame.locate(), expected);
            assert_eq!(frame.turned_green(hit), color == [0, 240, 60]);
        }
    }
}
