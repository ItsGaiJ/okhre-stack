// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "../windows-resource.rs"]
mod windows_resource;

fn main() {
    windows_resource::embed("Okhre Stack shim for PHP and Composer");
}
