// SPDX-License-Identifier: GPL-3.0-or-later

use slint_build::{CompilerConfiguration, DefaultTranslationContext, EmbedResourcesKind};

#[path = "../windows-resource.rs"]
mod windows_resource;

fn main() {
    build_id();
    windows_resource::embed("Okhre Stack");
    // No per-component context: a string moved to another component keeps
    // its translation.
    let config = CompilerConfiguration::new()
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None)
        // The fonts go into the exe as they are, with every glyph.
        .embed_resources(EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app-window.slint", config)
        .expect("failed to compile ui/app-window.slint");
}

/// Sets OKHRE_BUILD to the short commit id, or to nothing outside a git checkout.
fn build_id() {
    let id = std::process::Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|id| id.trim().to_owned())
        .unwrap_or_default();
    println!("cargo:rustc-env=OKHRE_BUILD={id}");
    // A new commit moves the branch ref that HEAD names.
    let git = std::path::Path::new("../../.git");
    println!("cargo:rerun-if-changed={}", git.join("HEAD").display());
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD"))
        && let Some(reference) = head.trim().strip_prefix("ref: ")
    {
        println!("cargo:rerun-if-changed={}", git.join(reference).display());
    }
    // A missing path would rerun this script, and the Slint compile, every build.
    let packed = git.join("packed-refs");
    if packed.exists() {
        println!("cargo:rerun-if-changed={}", packed.display());
    }
}
