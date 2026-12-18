// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared by the programs' build scripts: the icon and the version
//! information that Explorer's Properties and Task Manager show.

/// Embeds Ochre's icon, the product name, the workspace's version and
/// `description`, which Task Manager shows as the program's name.
pub fn embed(description: &str) {
    println!("cargo:rerun-if-changed=../../assets/ochre.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/ochre.ico")
        .set("ProductName", "Ochre Stack")
        .set("FileDescription", description)
        .set("LegalCopyright", "Copyright © 2026 ItsGaiJ");
    if let Err(err) = resource.compile() {
        panic!("cannot embed the icon and version information: {err}");
    }
}
