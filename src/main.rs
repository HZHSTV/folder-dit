mod browser;
mod cli;
mod controller;
mod formatting;
mod ipc;
mod model;
mod presentation;
mod services;
#[cfg(any(feature = "native-gui", test))]
mod view;

#[cfg(test)]
mod tests;

fn main() {
    cli::run();
}
