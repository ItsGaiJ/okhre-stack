// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "../windows-resource.rs"]
mod windows_resource;

fn main() {
    windows_resource::embed("Ochre Stack shim for PHP and Composer");
}
