mod protocol;
use anyhow::{Result, bail};
use clap::Parser;
use desktop::Desktop;
use protocol::{Mode, serve, write_json};

/// Automate a Linux Wayland or Windows desktop.
/// Coordinates are pixels in one monitor's screenshot, starting at (0, 0).
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    mode: Mode,
}

#[cfg(unix)]
fn shutdown_signal() -> Result<impl Future<Output = &'static str>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => "SIGINT",
            _ = terminate.recv() => "SIGTERM",
            _ = hangup.recv() => "SIGHUP",
        }
    })
}

#[cfg(windows)]
fn shutdown_signal() -> Result<impl Future<Output = &'static str>> {
    use tokio::signal::windows;
    let mut interrupt = windows::ctrl_c()?;
    let mut stop = windows::ctrl_break()?;
    let mut close = windows::ctrl_close()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => "Ctrl+C",
            _ = stop.recv() => "Ctrl+Break",
            _ = close.recv() => "console close",
        }
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let mode = Cli::parse().mode;
    let stop = shutdown_signal()?;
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
