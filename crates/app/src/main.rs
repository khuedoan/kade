//! The native desktop entry point is shared by Linux and macOS.

fn main() -> anyhow::Result<()> {
    kade_client::init_logging()?;
    kade_app::run()
}
