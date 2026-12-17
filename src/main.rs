mod application;
mod cmdline;
mod cr3;
mod image_cache;
mod marks;
mod recovery;
mod sort;

use application::APP_ID;
use application::Application;
use clap::Parser;
use cmdline::Options;
use env_logger::Builder;
use log::LevelFilter;
use std::path::Path;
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

    eframe::run_native(
        APP_ID,
        eframe::NativeOptions::default(),
        Box::new(|cc| Ok(Box::new(Application::new(cc, path)))),
    )?;

    // A clean exit, the copy on the RAM disk is not needed once all is on disk.
    if let Some(disk) = application::disk_file()
        && let Err(err) = recovery::remove_if_saved(Path::new(recovery::RAM_DISK), &disk)
    {
        log::warn!("{err}");
    }

    Ok(())
}
