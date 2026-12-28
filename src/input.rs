use crate::{
    Desktop,
    keyboard::{self, Key},
    platform::Controller,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::sleep;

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
    Key(Key),
    Button(Button),
}

// Keep each pending release recorded across await points. A cancelled future can
// then be followed by close(), and a failed release cannot skip the modifiers.
pub(crate) async fn release(controller: &Controller, held: &mut Vec<Held>) -> Result<()> {
    let mut result = Ok(());
    for i in (0..held.len()).rev() {
        match controller.send(held[i], false).await {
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

    pub(crate) async fn release_all(&mut self) -> Result<()> {
        release(self.backend.controller(), &mut self.held).await
    }

    async fn press(&mut self, input: Held) -> Result<()> {
        // A lost D-Bus reply does not prove the press wasn't delivered.
        self.backend.ensure_open()?;
        self.held.push(input);
        self.backend.controller().send(input, true).await
    }

    fn ready(&self, keyboard: bool) -> Result<()> {
        self.backend.ensure_open()?;
        ensure!(self.held.is_empty(), "unreleased input; close this session");
        if keyboard {
            ensure!(self.access.keyboard, "keyboard access required");
        } else {
            ensure!(self.access.pointer, "pointer access required");
        }
        Ok(())
    }

    pub async fn move_to(&mut self, index: usize, x: usize, y: usize) -> Result<()> {
        self.ready(false)?;
        let point = self.backend.monitor(index)?.logical_position(x, y)?;
        self.backend.validate(index)?;
        self.backend.motion(index, point).await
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
        let monitor = self.backend.monitor(index)?;
        let start = monitor.logical_position(from.0, from.1)?;
        let end = monitor.logical_position(to.0, to.1)?;
        self.move_to(index, from.0, from.1).await?;
        let result = async {
            self.press(Held::Button(button)).await?;
            for step in 1..=20 {
                sleep(Duration::from_millis(12)).await;
                let interpolate = |a, b| a + (b - a) * (step as f64 / 20.0);
                self.backend
                    .motion(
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
        self.backend.scroll(steps, horizontal).await
    }

    async fn chord(&mut self, codes: Vec<Key>) -> Result<()> {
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
