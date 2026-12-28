use super::{Backend, Portal};
use crate::{Button, input::Held, keyboard::Key};
use anyhow::{Context, Result};
use ashpd::desktop::{
    Session,
    remote_desktop::{Axis, KeyState, RemoteDesktop},
};
use std::time::Duration;

fn evdev(key: Key) -> i32 {
    match key {
        Key::Scan(code) => i32::from(code),
        Key::Meta => 125,
        Key::Home => 102,
        Key::Up => 103,
        Key::PageUp => 104,
        Key::Left => 105,
        Key::Right => 106,
        Key::End => 107,
        Key::Down => 108,
        Key::PageDown => 109,
        Key::Insert => 110,
        Key::Delete => 111,
    }
}

// A non-responsive compositor must not prevent the remaining release attempts.
async fn notify(call: impl Future<Output = ashpd::Result<()>>) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2), call)
        .await
        .context("portal input timed out; delivery unknown")??;
    Ok(())
}

impl Portal {
    fn control(&self) -> Result<(&RemoteDesktop, &Session<RemoteDesktop>)> {
        match self {
            Self::Control(remote, session) => Ok((remote, session)),
            Self::View(_) => anyhow::bail!("view-only session"),
        }
    }

    pub(crate) async fn send(&self, input: Held, pressed: bool) -> Result<()> {
        let state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let (remote, session) = self.control()?;
        match input {
            Held::Key(code) => {
                notify(remote.notify_keyboard_keycode(
                    session,
                    evdev(code),
                    state,
                    Default::default(),
                ))
                .await?
            }
            Held::Button(button) => {
                let code = match button {
                    Button::Left => 0x110,
                    Button::Right => 0x111,
                    Button::Middle => 0x112,
                };
                notify(remote.notify_pointer_button(session, code, state, Default::default()))
                    .await?;
            }
        }
        Ok(())
    }
}

impl Backend {
    pub(crate) async fn motion(&self, index: usize, (x, y): (f64, f64)) -> Result<()> {
        let (remote, session) = self.controller().control()?;
        notify(remote.notify_pointer_motion_absolute(
            session,
            self.feed(index)?.node,
            x,
            y,
            Default::default(),
        ))
        .await?;
        Ok(())
    }

    pub async fn scroll(&mut self, steps: i32, horizontal: bool) -> Result<()> {
        let (remote, session) = self.controller().control()?;
        let axis = if horizontal {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        notify(remote.notify_pointer_axis_discrete(session, axis, steps, Default::default()))
            .await?;
        Ok(())
    }
}
