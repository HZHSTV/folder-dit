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
#[cfg(any(feature = "native-gui", test))]
mod view;

#[cfg(test)]
mod tests;

fn main() {
    cli::run();
}
