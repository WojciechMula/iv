//! Order of the file list and the details shown next to file names.

use chrono::DateTime;
use chrono::Local;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Name,
    Extension,
    Size,
    Date,
}

impl SortBy {
    pub const ALL: [SortBy; 4] = [Self::Name, Self::Extension, Self::Size, Self::Date];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Extension => "extension",
            Self::Size => "size",
            Self::Date => "date",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|by| by.label() == label)
    }

    /// The following one, the last is followed by the first.
    pub fn next(self) -> Self {
        match self {
            Self::Name => Self::Extension,
            Self::Extension => Self::Size,
            Self::Size => Self::Date,
            Self::Date => Self::Name,
        }
    }
}

/// What is known about a file, apart from its name.
#[derive(Clone, Copy, Debug)]
pub struct Details {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Details {
    pub fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;

        Some(Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// Sorts files; those which are equal by the chosen criterion are ordered by name.
pub fn sort_files(
    files: &mut [PathBuf],
    details: &HashMap<PathBuf, Details>,
    by: SortBy,
    ascending: bool,
) {
    let extension = |path: &Path| {
        path.extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
    };
    let size = |path: &Path| details.get(path).map(|d| d.size);
    let modified = |path: &Path| details.get(path).and_then(|d| d.modified);

    files.sort_by(|a, b| {
        let order = match by {
            SortBy::Name => Ordering::Equal,
            SortBy::Extension => extension(a).cmp(&extension(b)),
            SortBy::Size => size(a).cmp(&size(b)),
            SortBy::Date => modified(a).cmp(&modified(b)),
        }
        .then_with(|| a.cmp(b));

        if ascending { order } else { order.reverse() }
    });
}

/// Size with a unit, like "1.5 MB"; units are multiples of 1024.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];

    if bytes < 1024 {
        return format!("{bytes} B");
    }

    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.95 would be printed as "1024.0".
    while value >= 1023.95 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }

    format!("{value:.1} {}", UNITS[unit])
}

/// Local time as "YYYY-MM-DD HH:MM:SS".
pub fn timestamp(time: SystemTime) -> String {
    DateTime::<Local>::from(time)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

#[cfg(test)]
mod test {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sorting() {
        let entry = |name: &str, size, seconds| {
            let modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
            (PathBuf::from(name), Details { size, modified })
        };
        let details = HashMap::from([
            entry("a.png", 30, 2),
            entry("b.JPG", 10, 3),
            entry("c.jpg", 10, 1),
        ]);
        let sorted = |by, ascending| {
            let mut files: Vec<PathBuf> = details.keys().cloned().collect();
            sort_files(&mut files, &details, by, ascending);
            files
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };

        assert_eq!(sorted(SortBy::Name, true), "a.png b.JPG c.jpg");
        assert_eq!(sorted(SortBy::Name, false), "c.jpg b.JPG a.png");
        assert_eq!(sorted(SortBy::Extension, true), "b.JPG c.jpg a.png");
        assert_eq!(sorted(SortBy::Size, true), "b.JPG c.jpg a.png");
        assert_eq!(sorted(SortBy::Size, false), "a.png c.jpg b.JPG");
        assert_eq!(sorted(SortBy::Date, true), "c.jpg a.png b.JPG");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    #[test]
    fn timestamp_format() {
        // The value depends on the time zone, the shape does not.
        let text = timestamp(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        let shape: String = text
            .chars()
            .map(|c| if c.is_ascii_digit() { 'd' } else { c })
            .collect();

        assert_eq!(shape, "dddd-dd-dd dd:dd:dd");
    }
}
