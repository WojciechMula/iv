mod application;
mod cmdline;
mod cr3;
mod image_cache;
mod jpeg_loader;
mod jxl_loader;
mod marks;
mod nef;
mod plugins;
mod raw;
mod recovery;
mod sort;
mod tiles;
mod usage;

use application::APP_ID;
use application::Application;
use clap::Parser;
use cmdline::Options;
use env_logger::Builder;
use log::LevelFilter;
use std::path::Path;
use std::path::absolute;
use std::time::Duration;
use std::time::Instant;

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
        Box::new(|cc| {
            close_on_ctrl_c(cc.egui_ctx.clone())?;
            Ok(Box::new(Application::new(cc, path)))
        }),
    )?;

    // A clean exit, the copy on the RAM disk is not needed once all is on disk.
    if let Some(disk) = application::disk_file()
        && let Err(err) = recovery::remove_if_saved(Path::new(recovery::RAM_DISK), &disk)
    {
        log::warn!("{err}");
    }

    Ok(())
}

/// Makes Ctrl-C in the console, SIGTERM and SIGHUP close the window, so
/// everything gets saved. A repeated one kills the program, in case it doesn't
/// respond.
fn close_on_ctrl_c(ctx: egui::Context) -> Result<(), ctrlc::Error> {
    // A closing terminal may send SIGHUP twice, at once.
    const REPEAT_AFTER: Duration = Duration::from_secs(1);

    let mut closing: Option<Instant> = None;
    ctrlc::set_handler(move || match closing {
        None => {
            closing = Some(Instant::now());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Some(since) if since.elapsed() >= REPEAT_AFTER => std::process::exit(130),
        Some(_) => (),
    })
}
