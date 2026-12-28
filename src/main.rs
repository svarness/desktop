use std::{
    fs::OpenOptions,
    io::{self, BufRead, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use desktop::{Access, Button, Desktop};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Automate a Wayland desktop through the user-approved XDG portals.
/// Coordinates are pixels in one monitor's screenshot, starting at (0, 0).
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    mode: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Reuse one session for newline-delimited JSON on stdin/stdout. Read-only by default.
    Serve {
        #[arg(long)]
        pointer: bool,
        #[arg(long)]
        keyboard: bool,
    },
    #[command(flatten)]
    Once(Action),
}

#[derive(Debug, Deserialize, Subcommand)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    /// List shared monitors, origins, pixel sizes and logical sizes.
    Monitors {},
    /// Write one monitor to a new PNG file. Never overwrites an existing file.
    Screenshot {
        path: PathBuf,
        #[arg(long)]
        monitor: Option<usize>,
    },
    /// Move to a screenshot pixel.
    Move {
        x: usize,
        y: usize,
        #[arg(long)]
        monitor: Option<usize>,
    },
    /// Move to a screenshot pixel and click once.
    Click {
        x: usize,
        y: usize,
        #[arg(long)]
        monitor: Option<usize>,
        #[arg(long, value_enum, default_value = "left")]
        #[serde(default)]
        button: Button,
    },
    /// Drag between two screenshot pixels on the same monitor.
    Drag {
        x: usize,
        y: usize,
        to_x: usize,
        to_y: usize,
        #[arg(long)]
        monitor: Option<usize>,
        #[arg(long, value_enum, default_value = "left")]
        #[serde(default)]
        button: Button,
    },
    /// Scroll at the current pointer. Positive is down (or right with --horizontal).
    Scroll {
        #[arg(allow_negative_numbers = true)]
        steps: i32,
        #[arg(long)]
        #[serde(default)]
        horizontal: bool,
    },
    /// Send a key or chord, e.g. ctrl+shift+a.
    Key { chord: String },
    /// Type ASCII text into the focused window using US keyboard positions.
    Type { text: String },
}

impl Mode {
    fn access(&self) -> Access {
        let (screen, pointer, keyboard) = match self {
            Self::Serve { pointer, keyboard } => (true, *pointer, *keyboard),
            Self::Once(Action::Monitors {} | Action::Screenshot { .. }) => (true, false, false),
            Self::Once(Action::Type { .. } | Action::Key { .. }) => (false, false, true),
            Self::Once(Action::Scroll { .. }) => (false, true, false),
            Self::Once(Action::Move { .. } | Action::Click { .. } | Action::Drag { .. }) => {
                (true, true, false)
            }
        };
        Access {
            screen,
            pointer,
            keyboard,
        }
    }
}

fn select_monitor(count: usize, requested: Option<usize>) -> Result<usize> {
    match requested {
        Some(i) if i < count => Ok(i),
        Some(i) => bail!("monitor {i} not in this session"),
        None if count == 1 => Ok(0),
        None => bail!("{count} monitors shared; specify a monitor index from `monitors`"),
    }
}

impl Action {
    async fn run(self, desktop: &mut Desktop) -> Result<Value> {
        let count = desktop.monitors().len();
        let index = |monitor| select_monitor(count, monitor);
        match self {
            Self::Monitors {} => return Ok(json!(desktop.monitors().collect::<Vec<_>>())),
            Self::Screenshot { monitor, path } => {
                let monitor = index(monitor)?;
                let bytes = desktop.screenshot(monitor)?;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .with_context(|| format!("creating {}", path.display()))?;
                file.write_all(&bytes)?;
                return Ok(json!({"monitor": monitor, "path": path, "bytes": bytes.len()}));
            }
            Self::Move { monitor, x, y } => desktop.move_to(index(monitor)?, x, y).await?,
            Self::Click {
                monitor,
                x,
                y,
                button,
            } => {
                desktop.move_to(index(monitor)?, x, y).await?;
                desktop.click(button).await?;
            }
            Self::Drag {
                monitor,
                x,
                y,
                to_x,
                to_y,
                button,
            } => {
                desktop
                    .drag(index(monitor)?, (x, y), (to_x, to_y), button)
                    .await?;
            }
            Self::Scroll { steps, horizontal } => desktop.scroll(steps, horizontal).await?,
            Self::Key { chord } => desktop.key(&chord).await?,
            Self::Type { text } => desktop.type_text(&text).await?,
        }
        Ok(json!({"ok": true}))
    }
}

const MAX_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    id: Value,
    #[serde(flatten, deserialize_with = "decode_action")]
    action: Result<Action>,
}

// Keep action errors alongside the id. Deserialize directly so duplicate fields
// reach Action's validator instead of being overwritten in a JSON map.
fn decode_action<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Result<Action>, D::Error> {
    Ok(Action::deserialize(d).map_err(|e| anyhow::anyhow!("{e}")))
}

fn read_request(input: &mut impl BufRead) -> io::Result<Option<Request>> {
    let mut line = Vec::new();
    // Allow a full payload plus CRLF, even when the terminator spans buffers.
    let mut limited = input.by_ref().take((MAX_REQUEST_BYTES + 2) as u64);
    if limited.read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.ends_with(b"\n") {
        line.pop();
        if line.ends_with(b"\r") {
            line.pop();
        }
    } else if limited.limit() == 0 {
        input.skip_until(b'\n')?;
    }

    let error = if line.len() > MAX_REQUEST_BYTES {
        anyhow::anyhow!("request exceeds {MAX_REQUEST_BYTES} bytes")
    } else {
        match serde_json::from_slice(&line) {
            Ok(request) => return Ok(Some(request)),
            Err(e) => e.into(),
        }
    };
    Ok(Some(Request {
        id: Value::Null,
        action: Err(error),
    }))
}

fn write_json(value: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}

async fn serve(desktop: &mut Desktop) -> Result<()> {
    // A dedicated reader lets Ctrl+C end an idle session without waiting for a newline.
    let (tx, mut rx) = mpsc::channel(1);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Some(request) = read_request(&mut input).transpose() {
            let failed = request.is_err();
            if tx.blocking_send(request).is_err() || failed {
                break;
            }
        }
    });
    while let Some(request) = rx.recv().await {
        let Request { id, action } = request?;
        let outcome = match action {
            Ok(action) => action.run(desktop).await,
            Err(e) => Err(e),
        };
        let reply = match outcome {
            Ok(result) => json!({"id":id, "result":result}),
            Err(e) => json!({"id":id, "error":format!("{e:#}")}),
        };
        write_json(reply)?;
        if desktop.has_pending_input() {
            bail!("could not release input; closing session");
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mode = Cli::parse().mode;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let stop = async {
        tokio::select! {
            _ = interrupt.recv() => "SIGINT",
            _ = terminate.recv() => "SIGTERM",
            _ = hangup.recv() => "SIGHUP",
        }
    };
    tokio::pin!(stop);
    let mut desktop = tokio::select! {
        biased;
        sig = &mut stop => bail!("cancelled by {sig}"),
        result = Desktop::open(mode.access()) => result?,
    };
    let result = tokio::select! {
        biased;
        sig = stop => Err(anyhow::anyhow!("interrupted by {sig}")),
        _ = desktop.closed() => Err(anyhow::anyhow!("portal session closed")),
        result = async {
            match mode {
                Mode::Serve { .. } => serve(&mut desktop).await,
                Mode::Once(action) => write_json(action.run(&mut desktop).await?),
            }
        } => result,
    };
    desktop.close().await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_selection_never_guesses_between_displays() {
        assert_eq!(select_monitor(1, None).unwrap(), 0);
        assert_eq!(select_monitor(2, Some(1)).unwrap(), 1);
        assert!(select_monitor(2, None).is_err());
        assert!(select_monitor(2, Some(2)).is_err());
    }

    #[test]
    fn json_requires_valid_actions_and_rejects_typos() {
        let req: Request = serde_json::from_str(r#"{"id":7,"op":"click","x":100,"y":80}"#).unwrap();
        assert_eq!(req.id, 7);
        assert!(matches!(
            req.action.unwrap(),
            Action::Click {
                button: Button::Left,
                monitor: None,
                ..
            }
        ));
    }

    #[test]
    fn invalid_actions_keep_the_id_and_never_overwrite_duplicate_fields() {
        for bad in [
            r#"{"id":"a","op":"click","x":0,"y":0,"buton":"right"}"#,
            r#"{"id":"a","op":"monitors","x":1}"#,
            r#"{"id":"a","op":"click","x":-1,"y":3}"#,
            r#"{"id":"a","op":"unknown"}"#,
            r#"{"id":"a"}"#,
            r#"{"op":"monitors","op":"key","chord":"enter","id":"a"}"#,
            r#"{"id":"a","op":"click","x":1,"x":2,"y":3}"#,
            r#"{"id":"a","op":"type","text":"a","te\u0078t":"b"}"#,
            r#"{"id":"a","op":"screenshot","path":"a","path":"b"}"#,
        ] {
            let req = read_request(&mut bad.as_bytes()).unwrap().unwrap();
            assert_eq!(req.id, "a", "{bad}");
            assert!(req.action.is_err(), "{bad}");
        }
    }

    #[test]
    fn bad_lines_each_produce_one_error_then_reading_resumes() {
        let valid = br#"{"id":7,"op":"monitors"}"#;
        let mut bytes = valid.to_vec();
        bytes.resize(3 * MAX_REQUEST_BYTES, b' ');
        bytes.extend_from_slice(valid);
        bytes.extend_from_slice(b"\n{invalid}\n{\"id\":1,\"op\":\"\xff\"}\n");
        bytes.extend_from_slice(b"{\"id\":1,\"id\":2,\"op\":\"monitors\"}\n");
        bytes.extend_from_slice(valid);
        let mut input = io::BufReader::with_capacity(13, bytes.as_slice());
        for _ in 0..4 {
            let req = read_request(&mut input).unwrap().unwrap();
            assert!(req.id.is_null());
            assert!(req.action.is_err());
        }
        let req = read_request(&mut input).unwrap().unwrap();
        assert_eq!(req.id, 7);
        assert!(matches!(req.action, Ok(Action::Monitors {})));
        assert!(read_request(&mut input).unwrap().is_none());
    }

    #[test]
    fn size_limit_excludes_the_line_ending() {
        for ending in ["\n", "\r\n", ""] {
            for len in [MAX_REQUEST_BYTES, MAX_REQUEST_BYTES + 1] {
                let mut bytes = br#"{"op":"monitors"}"#.to_vec();
                bytes.resize(len, b' ');
                bytes.extend_from_slice(ending.as_bytes());
                let mut input = bytes.as_slice();
                let req = read_request(&mut input).unwrap().unwrap();
                assert_eq!(req.action.is_ok(), len == MAX_REQUEST_BYTES);
                assert!(read_request(&mut input).unwrap().is_none());
            }
        }
    }

    #[test]
    fn cli_limits_devices_to_the_command() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let access = |args: &str| {
            Cli::try_parse_from(args.split_whitespace())
                .unwrap()
                .mode
                .access()
        };
        let view = access("desktop serve");
        assert!(view.screen && !view.pointer && !view.keyboard);
        let shot = access("desktop screenshot new.png --monitor 0");
        assert!(shot.screen && !shot.pointer && !shot.keyboard);
        let scroll = access("desktop scroll -2");
        assert!(scroll.pointer && !scroll.screen && !scroll.keyboard);
        let key = access("desktop key ctrl+a");
        assert!(key.keyboard && !key.screen && !key.pointer);
    }
}
