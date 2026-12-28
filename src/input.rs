use std::time::Duration;

use anyhow::{Context, Result, ensure};
use ashpd::desktop::{
    Session,
    remote_desktop::{Axis, KeyState, RemoteDesktop},
};
use serde::Deserialize;
use tokio::time::sleep;

use crate::{Desktop, Portal, keyboard};

#[derive(Clone, Copy, Debug, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy)]
pub(crate) enum Held {
    Key(i32),
    Button(Button),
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

    async fn send(&self, input: Held, state: KeyState) -> Result<()> {
        let (remote, session) = self.control()?;
        match input {
            Held::Key(code) => {
                notify(remote.notify_keyboard_keycode(session, code, state, Default::default()))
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

// Keep each pending release recorded across await points. A cancelled future can
// then be followed by close(), and a failed release cannot skip the modifiers.
pub(crate) async fn release(portal: &Portal, held: &mut Vec<Held>) -> Result<()> {
    let mut result = Ok(());
    for i in (0..held.len()).rev() {
        match portal.send(held[i], KeyState::Released).await {
            Ok(()) => {
                held.remove(i);
            }
            Err(e) => result = Err(e),
        }
    }
    result.context("failed to release input")
}

impl Desktop {
    /// True after a cancelled operation or a failed release. Close before any more input.
    pub fn has_pending_input(&self) -> bool {
        !self.held.is_empty()
    }

    fn portal(&self) -> &Portal {
        self.portal.as_ref().unwrap()
    }

    pub(crate) async fn release_all(&mut self) -> Result<()> {
        release(self.portal.as_ref().unwrap(), &mut self.held).await
    }

    async fn press(&mut self, input: Held) -> Result<()> {
        // A lost D-Bus reply does not prove the press wasn't delivered.
        self.ensure_open()?;
        self.held.push(input);
        self.portal().send(input, KeyState::Pressed).await
    }

    fn ready(&self, keyboard: bool) -> Result<()> {
        self.ensure_open()?;
        ensure!(self.held.is_empty(), "unreleased input; close this session");
        if keyboard {
            ensure!(self.access.keyboard, "keyboard access required");
        } else {
            ensure!(self.access.pointer, "pointer access required");
        }
        Ok(())
    }

    async fn motion(&self, index: usize, (x, y): (f64, f64)) -> Result<()> {
        let (remote, session) = self.portal().control()?;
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

    pub async fn move_to(&mut self, index: usize, x: usize, y: usize) -> Result<()> {
        self.ready(false)?;
        let point = self.feed(index)?.monitor.logical_position(x, y)?;
        self.inspect(index, |_| ())?;
        self.motion(index, point).await
    }

    /// Click at the current pointer location, without moving it.
    pub async fn click(&mut self, button: Button) -> Result<()> {
        self.ready(false)?;
        let press = self.press(Held::Button(button)).await;
        self.release_all().await?;
        press
    }

    pub async fn drag(
        &mut self,
        index: usize,
        from: (usize, usize),
        to: (usize, usize),
        button: Button,
    ) -> Result<()> {
        let monitor = self.feed(index)?.monitor;
        let start = monitor.logical_position(from.0, from.1)?;
        let end = monitor.logical_position(to.0, to.1)?;
        self.move_to(index, from.0, from.1).await?;
        let result = async {
            self.press(Held::Button(button)).await?;
            for step in 1..=20 {
                sleep(Duration::from_millis(12)).await;
                let interpolate = |a, b| a + (b - a) * (step as f64 / 20.0);
                self.motion(
                    index,
                    (interpolate(start.0, end.0), interpolate(start.1, end.1)),
                )
                .await?;
            }
            Ok(())
        }
        .await;
        self.release_all().await?;
        result
    }

    /// Discrete wheel steps at the current pointer. Positive steps go down or right.
    pub async fn scroll(&mut self, steps: i32, horizontal: bool) -> Result<()> {
        self.ready(false)?;
        let (remote, session) = self.portal().control()?;
        let axis = if horizontal {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        notify(remote.notify_pointer_axis_discrete(session, axis, steps, Default::default()))
            .await?;
        Ok(())
    }

    async fn chord(&mut self, codes: Vec<i32>) -> Result<()> {
        self.ready(true)?;
        for code in codes {
            if let Err(error) = self.press(Held::Key(code)).await {
                self.release_all().await?;
                return Err(error);
            }
        }
        self.release_all().await
    }

    pub async fn key(&mut self, chord: &str) -> Result<()> {
        self.chord(keyboard::chord(chord)?).await
    }

    /// Type printable ASCII, tab and newline using a US layout, without touching the clipboard.
    pub async fn type_text(&mut self, text: &str) -> Result<()> {
        self.ready(true)?;
        for codes in keyboard::text(text)? {
            self.chord(codes).await?;
        }
        Ok(())
    }
}
