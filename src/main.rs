mod application;
mod cmdline;
mod cr3;
mod image_cache;
mod marks;
mod sort;

use application::Application;
use clap::Parser;
use cmdline::Options;
use env_logger::Builder;
use log::LevelFilter;
use std::path::absolute;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Builder::from_default_env()
        .filter_level(LevelFilter::Info)
        .init();

    let opts = Options::parse();
    let path = match opts.path {
        Some(path) => Some(absolute(path)?),
        None => None,
    };

    Ok(eframe::run_native(
        "iv",
        eframe::NativeOptions::default(),
        Box::new(|cc| Ok(Box::new(Application::new(cc, path)))),
    )?)
}
