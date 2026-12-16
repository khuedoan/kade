//! Prepare an unsigned record and content-addressed artifact from local files.

fn main() -> anyhow::Result<()> {
    use anyhow::{anyhow, ensure};
    use kade_release::Package;
    use std::env;
    use std::fs::File;
    use std::path::Path;

    let values = env::args().skip(1).collect::<Vec<_>>();
    let [feed, channel, target, sequence, version, source, output] = values.as_slice() else {
        return Err(anyhow!(
            "Usage: pack FEED_URL CHANNEL TARGET SEQUENCE VERSION INPUT STAGE"
        ));
    };
    let output = Path::new(output);
    ensure!(output.is_dir(), "Use an existing staging directory");
    let file = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(output.join("artifact"))?;
    let package = Package::prepare(
        feed,
        channel.parse()?,
        target.parse()?,
        sequence.parse()?,
        version.parse()?,
        Path::new(source),
        &file,
    )?;
    let record = File::options()
        .create_new(true)
        .write(true)
        .open(output.join("payload.json"))?;
    package.write(record)?;
    println!("{}", package.artifact_name());
    Ok(())
}
