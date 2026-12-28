mod marker;
mod portal;
mod target;

fn main() -> anyhow::Result<()> {
    target::run()
}
