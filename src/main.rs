mod cli;
mod controller;
mod formatting;
mod model;
mod presentation;
mod services;
mod view;

#[cfg(test)]
mod tests;

fn main() {
    cli::run();
}
