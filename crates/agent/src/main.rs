// SPDX-License-Identifier: GPL-3.0-or-later

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "ochre-agent", version, about = "Ochre Stack agent")]
struct Args {}

fn main() -> anyhow::Result<()> {
    let _args = Args::parse();
    Ok(())
}
