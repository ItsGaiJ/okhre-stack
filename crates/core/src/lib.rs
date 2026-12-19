// SPDX-License-Identifier: GPL-3.0-or-later

//! Domain types, config model, port math and template rendering.
//!
//! Pure logic only: no Windows (or other OS) types live here.

pub mod certs;
pub mod config;
pub mod connection;
pub mod cron;
pub mod database;
pub mod hosts;
pub mod layout;
pub mod lifecycle;
pub mod nginx;
pub mod okhre_toml;
pub mod php_ini;
pub mod plan;
pub mod ports;
pub mod process;
pub mod project;
pub mod provider;
pub mod release;
pub mod service;
pub mod shim;
pub mod slots;
pub mod time;
pub mod uninstall;
pub mod version;
pub mod xdebug;

/// Microsoft's page for the Visual C++ Redistributable, which PHP needs.
pub const VC_REDIST_PAGE: &str =
    "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist";
