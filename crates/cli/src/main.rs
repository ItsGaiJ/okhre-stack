// SPDX-License-Identifier: GPL-3.0-or-later

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "ochre", version, about = "Ochre Stack command-line client")]
struct Args {}

fn main() -> anyhow::Result<()> {
    let _args = Args::parse();
    Ok(())
}
