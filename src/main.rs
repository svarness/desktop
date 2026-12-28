mod capture;
mod marker;
mod portal;
mod target;

fn main() -> anyhow::Result<()> {
    gst::init()?;
    target::run()
}
