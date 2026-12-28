mod inputs;
mod marker;
mod portal;
mod target;

use clap::Parser;

#[derive(Parser)]
struct Options {
    /// Also test typing, Ctrl+A, wheel scrolling and a left-button drag in the probe.
    #[arg(long)]
    input: bool,
}

fn main() -> anyhow::Result<()> {
    target::run(Options::parse().input)
}
