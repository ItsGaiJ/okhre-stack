// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("ochre-helper {}", env!("CARGO_PKG_VERSION"));
    }
}
