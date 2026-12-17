//! Keeps a copy of the unsaved state on a RAM disk, so that it survives a crash.
//!
//! Each process has its own directory with the state and a lock file. The lock
//! is held as long as the process lives, so a directory which can be locked was
//! left by a process which didn't end cleanly.
//!
//! Only Linux is supported, elsewhere nothing is kept.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use platform::create_private;
use platform::is_private;
use platform::user_id;

pub const RAM_DISK: &str = "/dev/shm";
/// The state is written to the RAM disk at most this often.
const WRITE_INTERVAL: Duration = Duration::from_millis(500);
const STATE_FILE: &str = "state.ron";
const LOCK_FILE: &str = "lock";

/// Values as the application saves them.
#[derive(Debug, Default, PartialEq)]
pub struct State(BTreeMap<String, String>);

impl State {
    fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        ron::from_str(&text).ok().map(Self)
    }
}

impl eframe::Storage for State {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

/// Unsaved state of a process which didn't end cleanly.
pub struct Found {
    pub state: State,
    pub modified: SystemTime,
}

pub struct Recovery {
    dir: PathBuf,
    _lock: File,
    written: Option<State>,
    last_write: Option<Instant>,
    /// When the regular save to disk has to happen, to include the last change.
    disk_due: Option<Instant>,
    /// Abandoned directories, removed once our own copy is written.
    leftovers: Vec<PathBuf>,
}

impl Recovery {
    /// Creates the directory of this process and returns the newest abandoned state.
    pub fn open(base: &Path) -> io::Result<(Self, Option<Found>)> {
        let uid = user_id()?;
        let prefix = format!("iv-{uid}-");
        let dir = own_dir(base)?;

        let mut leftovers = Vec::new();
        let mut found: Option<Found> = None;
        for entry in std::fs::read_dir(base)? {
            let entry = entry?;
            let ours = entry.file_name().to_string_lossy().starts_with(&prefix);
            let path = entry.path();
            if !ours || !is_private(&path, uid) || lock(&path).is_err() {
                continue;
            }

            let file = path.join(STATE_FILE);
            let modified = std::fs::metadata(&file).and_then(|m| m.modified());
            if let (Ok(modified), Some(state)) = (modified, State::read(&file))
                && found.as_ref().is_none_or(|f| f.modified < modified)
            {
                found = Some(Found { state, modified });
            }
            // A process with the same identifier may have left our directory.
            if path != dir {
                leftovers.push(path);
            }
        }

        match create_private(&dir) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
            _ => (),
        }
        // The base is writable by everyone, somebody else could create it.
        if !is_private(&dir, uid) {
            return Err(io::Error::other(format!(
                "'{}' is not a private directory",
                dir.display()
            )));
        }

        let recovery = Self {
            _lock: lock(&dir)?,
            dir,
            written: None,
            last_write: None,
            disk_due: None,
            leftovers,
        };

        Ok((recovery, found))
    }

    /// Writes the state if it has changed; to be called after each frame.
    pub fn update(&mut self, ctx: &egui::Context, state: impl FnOnce() -> State) {
        let now = Instant::now();
        let wait = self
            .last_write
            .map(|last| WRITE_INTERVAL.saturating_sub(now - last))
            .filter(|wait| !wait.is_zero());

        if let Some(wait) = wait {
            // Look again later, even if nothing else happens. The margin keeps
            // the frame from arriving just before the interval ends.
            ctx.request_repaint_after(wait + Duration::from_millis(50));
        } else {
            match self.write(state()) {
                Ok(true) => {
                    self.last_write = Some(now);
                    // eframe saves to disk when a frame is drawn after its interval.
                    self.disk_due = Some(now + Duration::from_secs(31));
                }
                Ok(false) => (),
                Err(err) => {
                    self.last_write = Some(now);
                    log::error!("Can't write to '{}': {err}", self.dir.display());
                }
            }
        }

        self.disk_due = self.disk_due.filter(|&due| due > now);
        if let Some(due) = self.disk_due {
            ctx.request_repaint_after(due - now);
        }
    }

    /// Writes the state, unless it's the same as the last written one.
    pub fn write(&mut self, state: State) -> io::Result<bool> {
        if self.written.as_ref() == Some(&state) {
            return Ok(false);
        }

        let text = ron::to_string(&state.0).map_err(io::Error::other)?;
        // The file is replaced at once, so it's never partially written.
        let temporary = self.dir.join("state.tmp");
        File::create(&temporary)?.write_all(text.as_bytes())?;
        std::fs::rename(temporary, self.dir.join(STATE_FILE))?;
        self.written = Some(state);

        for leftover in self.leftovers.drain(..) {
            if let Err(err) = std::fs::remove_dir_all(&leftover) {
                log::warn!("Can't remove '{}': {err}", leftover.display());
            }
        }

        Ok(true)
    }
}

/// Removes the directory of this process, provided that everything in its state
/// is also present in the file on disk.
pub fn remove_if_saved(base: &Path, disk: &Path) -> io::Result<()> {
    let dir = own_dir(base)?;
    let Some(state) = State::read(&dir.join(STATE_FILE)) else {
        return Ok(());
    };
    let saved = State::read(disk).unwrap_or_default();

    if state
        .0
        .iter()
        .all(|(key, value)| saved.0.get(key) == Some(value))
    {
        std::fs::remove_dir_all(dir)
    } else {
        Err(io::Error::other(format!(
            "'{}' is not up to date, keeping '{}'",
            disk.display(),
            dir.display()
        )))
    }
}

fn own_dir(base: &Path) -> io::Result<PathBuf> {
    Ok(base.join(format!("iv-{}-{}", user_id()?, std::process::id())))
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io;
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    pub fn user_id() -> io::Result<u32> {
        Ok(std::fs::metadata("/proc/self")?.uid())
    }

    /// Creates a directory which only the user can access.
    pub fn create_private(dir: &Path) -> io::Result<()> {
        std::fs::DirBuilder::new().mode(0o700).create(dir)
    }

    /// Whether it's a directory which only the user can access.
    pub fn is_private(path: &Path, uid: u32) -> bool {
        std::fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    }
}

/// Without the user's identifier nothing gets opened.
#[cfg(not(target_os = "linux"))]
mod platform {
    use std::io;
    use std::path::Path;

    pub fn user_id() -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn create_private(_dir: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn is_private(_path: &Path, _uid: u32) -> bool {
        false
    }
}

/// Locks the directory; fails if another process holds the lock.
fn lock(dir: &Path) -> io::Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    file.try_lock()?;

    Ok(file)
}

#[cfg(all(test, target_os = "linux"))]
mod test {
    use super::*;
    use eframe::Storage as _;

    fn state(value: &str) -> State {
        let mut state = State::default();
        state.set_string("marked", value.to_owned());
        state
    }

    fn base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("iv-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn abandoned_state_is_found_and_removed() {
        let base = base("abandoned");
        let abandoned = base.join(format!("iv-{}-0", user_id().unwrap()));
        create_private(&abandoned).unwrap();
        std::fs::write(abandoned.join(STATE_FILE), r#"{"marked":"a \"b\"\n"}"#).unwrap();

        let (mut recovery, found) = Recovery::open(&base).unwrap();
        assert_eq!(found.map(|f| f.state), Some(state("a \"b\"\n")));
        // Kept until our own copy exists.
        assert!(abandoned.exists());
        assert!(recovery.write(state("c")).unwrap());
        assert!(!recovery.write(state("c")).unwrap());
        assert!(!abandoned.exists());

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn locked_directory_is_left_alone() {
        let base = base("locked");
        let running = base.join(format!("iv-{}-0", user_id().unwrap()));
        create_private(&running).unwrap();
        std::fs::write(running.join(STATE_FILE), r#"{"marked":"a"}"#).unwrap();
        let _lock = lock(&running).unwrap();

        let (mut recovery, found) = Recovery::open(&base).unwrap();
        assert!(found.is_none());
        recovery.write(state("b")).unwrap();
        assert!(running.exists());

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn removed_only_when_saved() {
        let base = base("saved");
        let disk = base.join("app.ron");
        let (mut recovery, _) = Recovery::open(&base).unwrap();
        recovery.write(state("new")).unwrap();
        let dir = own_dir(&base).unwrap();

        std::fs::write(&disk, r#"{"marked":"old"}"#).unwrap();
        assert!(remove_if_saved(&base, &disk).is_err());
        assert!(dir.exists());

        std::fs::write(&disk, r#"{"marked":"new","window":""}"#).unwrap();
        remove_if_saved(&base, &disk).unwrap();
        assert!(!dir.exists());

        std::fs::remove_dir_all(base).unwrap();
    }
}
