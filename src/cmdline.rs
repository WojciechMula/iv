use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug)]
pub struct Options {
    /// Image to show, or directory to list
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}
