#[cfg(target_os = "linux")]
mod inputs;
#[cfg(target_os = "linux")]
mod marker;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod target;
#[cfg(windows)]
#[path = "windows.rs"]
mod target;

use clap::Parser;

#[derive(Parser)]
struct Options {
    #[cfg_attr(
        target_os = "linux",
        arg(help = "Also test typing, Ctrl+A, scrolling and drag cancellation inside the probe")
    )]
    #[cfg_attr(
        windows,
        arg(help = "Move the pointer 32 pixels and back. No clicks or keys are sent")
    )]
    #[arg(long)]
    input: bool,
}

fn main() -> anyhow::Result<()> {
    target::run(Options::parse().input)
}
