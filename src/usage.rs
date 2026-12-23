//! Local record of which features get used; nothing is sent anywhere.
//!
//! Each use appends a line with the date and the feature to a log file, so
//! several running instances don't overwrite each other's counts.

use std::collections::HashMap;
use std::io;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;

pub const FILE_NAME: &str = "usage.log";

macro_rules! features {
    ($($feature:ident => $label:literal,)*) => {
        /// The names are written to the log, renaming one loses its history.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Feature {
            $($feature,)*
        }

        impl Feature {
            pub const ALL: &[Feature] = &[$(Self::$feature,)*];

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$feature => $label,)*
                }
            }
        }
    };
}

features! {
    StartWithPath => "Start with a path on the command line",
    NextImageKey => "Next image (key)",
    PreviousImageKey => "Previous image (key)",
    FirstImageKey => "First image (key)",
    LastImageKey => "Last image (key)",
    WheelMove => "Next/previous image (mouse wheel)",
    FileClick => "Select a file on the list",
    DirectoryClick => "Enter a directory on the list",
    HistoryClick => "Enter a directory from the history",
    TypedPath => "Go to a typed path",
    PastedPath => "Go to a pasted path",
    FitKey => "Fit to window (X)",
    OriginalSizeKey => "Original size (Z)",
    DoubleClickZoom => "Original size by double click",
    DragPan => "Drag the image",
    ArrowScroll => "Scroll with arrows",
    ShiftArrowScroll => "Scroll with Shift + arrows",
    CtrlArrowScroll => "Scroll with Ctrl + arrows",
    CtrlShiftArrowScroll => "Scroll with Ctrl + Shift + arrows",
    Rotate => "Rotate",
    FullscreenKey => "Fullscreen (F)",
    FullscreenMenu => "Fullscreen (menu)",
    SidePanel => "Show or hide the side panel",
    HistoryPanel => "Open the history",
    Overlay => "Show or hide position and name",
    Help => "Help",
    Configuration => "Configuration",
    SortKey => "Change sort criterion (S)",
    SortOrderKey => "Change sort order (Shift + S)",
    SortList => "Change sort criterion (list)",
    SortOrderButton => "Change sort order (button)",
    FilterKey => "Filter by marks (Shift + M)",
    FilterList => "Filter by marks (list)",
    Mark => "Mark or unmark",
    UndoMarksKey => "Undo marks (key)",
    UndoMarksMenu => "Undo marks (menu)",
    ClearMarks => "Clear marks",
    TrashKey => "Trash an image (Delete)",
    TrashMenu => "Trash an image (menu)",
    TrashListed => "Trash all listed files",
    NewDirectory => "Create a directory",
    DragMove => "Move a file by dragging",
    DragCopy => "Copy a file by dragging",
    DragLink => "Symlink a file by dragging",
    MoveMarked => "Move marked files",
    CopyMarked => "Copy marked files",
    LinkMarked => "Symlink marked files",
    PluginKey => "Run a plugin (shortcut)",
    PluginMenu => "Run a plugin (menu)",
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub count: u64,
    /// The latest day of use, as "YYYY-MM-DD"; empty if never used.
    pub last: String,
}

#[derive(Default)]
pub struct Usage {
    file: Option<PathBuf>,
    /// By the name of the feature.
    stats: HashMap<String, Stats>,
    /// Set while the input comes from a held key, which is a single use.
    pub muted: bool,
}

impl Usage {
    /// Reads the log; without a file nothing is written.
    pub fn open(file: Option<PathBuf>) -> Self {
        let mut usage = Self::default();
        if let Some(path) = &file {
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    for (day, name) in text.lines().filter_map(|line| line.split_once(' ')) {
                        usage.count(day, name);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => log::warn!("Can't read '{}': {err}", path.display()),
            }
        }
        usage.file = file;
        usage
    }

    pub fn record(&mut self, feature: Feature) {
        if self.muted {
            return;
        }

        let day = chrono::Local::now().format("%F").to_string();
        let name = format!("{feature:?}");
        self.count(&day, &name);

        if let Some(path) = &self.file
            && let Err(err) = append(path, &format!("{day} {name}\n"))
        {
            log::warn!("Can't write to '{}': {err}", path.display());
        }
    }

    /// All features, the most used first.
    pub fn summary(&self) -> Vec<(Feature, Stats)> {
        let mut summary: Vec<(Feature, Stats)> = Feature::ALL
            .iter()
            .map(|&feature| {
                let stats = self.stats.get(&format!("{feature:?}"));
                (feature, stats.cloned().unwrap_or_default())
            })
            .collect();
        summary.sort_by_key(|(_, stats)| std::cmp::Reverse(stats.count));
        summary
    }

    fn count(&mut self, day: &str, name: &str) {
        let stats = self.stats.entry(name.to_owned()).or_default();
        stats.count += 1;
        if stats.last.as_str() < day {
            stats.last = day.to_owned();
        }
    }
}

fn append(path: &Path, line: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn log_round_trip() {
        let dir = std::env::temp_dir().join(format!("iv-usage-{}", std::process::id()));
        let path = dir.join(FILE_NAME);

        let mut usage = Usage::open(Some(path.clone()));
        usage.record(Feature::Mark);
        usage.record(Feature::Rotate);
        usage.record(Feature::Mark);
        usage.muted = true;
        usage.record(Feature::Mark);

        let summary = Usage::open(Some(path)).summary();
        assert_eq!(summary.len(), Feature::ALL.len());
        assert_eq!((summary[0].0, summary[0].1.count), (Feature::Mark, 2));
        assert_eq!((summary[1].0, summary[1].1.count), (Feature::Rotate, 1));
        assert_eq!(summary[2].1, Stats::default());

        std::fs::remove_dir_all(dir).unwrap();
    }
}
