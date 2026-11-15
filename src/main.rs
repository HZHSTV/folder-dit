#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod browser;
mod cli;
mod controller;
#[cfg(all(
    feature = "gpui-desktop",
    any(target_os = "macos", target_os = "windows")
))]
mod desktop;
mod formatting;
mod ipc;
mod model;
mod presentation;
#[cfg(any(
    test,
    all(
        feature = "gpui-desktop",
        any(target_os = "macos", target_os = "windows")
    )
))]
mod search_query;
mod services;
#[cfg(feature = "native-gui")]
mod view;
#[cfg(windows)]
mod windows_console;

#[cfg(all(test, feature = "native-gui"))]
mod tests;

fn main() {
    #[cfg(windows)]
    windows_console::attach_parent();
    cli::run();
}
