mod core;
mod gui;

use std::env;
use std::path::PathBuf;

fn main() {
    let start_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    gui::run_gui(start_dir);
}

