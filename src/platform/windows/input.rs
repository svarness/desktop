use std::mem::size_of;

use anyhow::{Context, Result, ensure};
use windows::Win32::{
    Foundation::RECT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::WHEEL_DELTA},
};

use super::Backend;
use crate::{Button, input::Held, keyboard::Key};

pub(crate) struct Controller;

fn send(input: INPUT) -> Result<()> {
    // SAFETY: the discriminant selects the initialized union member and the
    // slice lives for the entire synchronous call. Never retry ambiguous input.
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    ensure!(
        sent == 1,
        "SendInput failed; check the active desktop and target privilege level"
    );
    Ok(())
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}

fn keyboard(key: Key, pressed: bool) -> KEYBDINPUT {
    let mut flags = KEYEVENTF_SCANCODE;
    if !pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    if !matches!(key, Key::Scan(_)) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = match key {
        Key::Scan(code) => u16::from(code),
        Key::Meta => 0x5b,
        Key::Home => 0x47,
        Key::Up => 0x48,
        Key::PageUp => 0x49,
        Key::Left => 0x4b,
        Key::Right => 0x4d,
        Key::End => 0x4f,
        Key::Down => 0x50,
        Key::PageDown => 0x51,
        Key::Insert => 0x52,
        Key::Delete => 0x53,
    };
    KEYBDINPUT {
        wScan: scan,
        dwFlags: flags,
        ..Default::default()
    }
}

impl Controller {
    pub(super) fn emit(input: Held, pressed: bool) -> Result<()> {
        match input {
            Held::Key(key) => send(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: keyboard(key, pressed),
                },
            }),
            Held::Button(button) => {
                let flag = match (button, pressed) {
                    (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
                    (Button::Left, false) => MOUSEEVENTF_LEFTUP,
                    (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                    (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
                    (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                    (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
                };
                send(mouse(flag, 0, 0, 0))
            }
        }
    }

    pub(crate) async fn send(&self, input: Held, pressed: bool) -> Result<()> {
        Self::emit(input, pressed)?;
        // Give cancellation a chance between keystrokes in a long string.
        tokio::task::yield_now().await;
        Ok(())
    }
}

// The full virtual desktop, including displays left of or above the primary.
fn absolute(bounds: RECT, origin: (i32, i32), point: (f64, f64)) -> (i32, i32) {
    let axis = |lo: i32, hi: i32, offset: i32, pos: f64| {
        let fraction = (f64::from(offset - lo) + pos) / f64::from(hi - lo);
        (fraction * 65536.0).clamp(0.0, 65535.0) as i32
    };
    (
        axis(bounds.left, bounds.right, origin.0, point.0),
        axis(bounds.top, bounds.bottom, origin.1, point.1),
    )
}

fn wheel(steps: i32, horizontal: bool) -> Result<i32> {
    let delta = WHEEL_DELTA as i32;
    steps
        .checked_mul(if horizontal { delta } else { -delta })
        .context("wheel delta out of range")
}

impl Backend {
    pub(crate) async fn motion(&self, index: usize, point: (f64, f64)) -> Result<()> {
        self.validate(index)?;
        let target = self.displays[index].rect;
        let bounds = self.displays.iter().fold(target, |r, d| RECT {
            left: r.left.min(d.rect.left),
            top: r.top.min(d.rect.top),
            right: r.right.max(d.rect.right),
            bottom: r.bottom.max(d.rect.bottom),
        });
        let (x, y) = absolute(bounds, (target.left, target.top), point);
        send(mouse(
            MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK,
            x,
            y,
            0,
        ))
    }

    pub(crate) async fn scroll(&self, steps: i32, horizontal: bool) -> Result<()> {
        let flag = if horizontal {
            MOUSEEVENTF_HWHEEL
        } else {
            MOUSEEVENTF_WHEEL
        };
        send(mouse(flag, 0, 0, wheel(steps, horizontal)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_coordinates_hit_physical_pixels_on_negative_origins() {
        let bounds = RECT {
            left: -1920,
            top: -80,
            right: 3440,
            bottom: 1440,
        };
        for (origin, pixel) in [
            ((-1920, -80), (0, 0)),
            ((-1920, -80), (1919, 1079)),
            ((0, 0), (0, 0)),
            ((0, 0), (3439, 1439)),
        ] {
            let (x, y) = absolute(bounds, origin, (pixel.0 as f64 + 0.5, pixel.1 as f64 + 0.5));
            assert_eq!(
                (x * 5360 / 65536 - 1920, y * 1520 / 65536 - 80),
                (origin.0 + pixel.0, origin.1 + pixel.1)
            );
        }
    }

    #[test]
    fn key_release_preserves_the_extended_prefix() {
        let left = keyboard(Key::Left, false);
        assert_eq!(left.wScan, 0x4b);
        assert_eq!(
            left.dwFlags,
            KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
        );
        assert_eq!(keyboard(Key::Scan(30), true).dwFlags, KEYEVENTF_SCANCODE);
    }

    #[test]
    fn positive_steps_scroll_down_or_right() {
        assert_eq!(wheel(2, false).unwrap(), -240);
        assert_eq!(wheel(2, true).unwrap(), 240);
        assert!(wheel(i32::MIN, false).is_err());
    }
}
