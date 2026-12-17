//! Files marked by the user and the history of changes of the marks.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

/// How many changes can be undone in a directory.
const UNDO_LIMIT: usize = 10_000;

/// Files whose marks were flipped by a single operation.
type Change = Vec<PathBuf>;

/// Changes of each directory, the latest last.
pub type UndoStacks = HashMap<PathBuf, Vec<Change>>;

#[derive(Default)]
pub struct Marks {
    /// Marked files of all directories.
    pub files: HashSet<PathBuf>,
    pub undo: UndoStacks,
}

impl Marks {
    pub fn contains(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    /// Marks or unmarks a file of the directory.
    pub fn toggle(&mut self, dir: &Path, path: PathBuf) {
        self.apply(dir, vec![path]);
    }

    /// Unmarks all files of the directory.
    pub fn clear(&mut self, dir: &Path) {
        let change: Change = self
            .files
            .iter()
            .filter(|path| path.parent() == Some(dir))
            .cloned()
            .collect();
        if !change.is_empty() {
            self.apply(dir, change);
        }
    }

    /// Reverts the latest change in the directory and returns the affected files.
    pub fn undo(&mut self, dir: &Path) -> Option<Vec<PathBuf>> {
        let stack = self.undo.get_mut(dir)?;
        let change = stack.pop()?;
        if stack.is_empty() {
            self.undo.remove(dir);
        }
        self.flip(&change);

        Some(change)
    }

    pub fn can_undo(&self, dir: &Path) -> bool {
        self.undo.contains_key(dir)
    }

    fn apply(&mut self, dir: &Path, change: Change) {
        self.flip(&change);

        let stack = self.undo.entry(dir.to_owned()).or_default();
        stack.push(change);
        if stack.len() > UNDO_LIMIT {
            stack.remove(0);
        }
    }

    fn flip(&mut self, change: &[PathBuf]) {
        for path in change {
            if !self.files.remove(path) {
                self.files.insert(path.clone());
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn undo_per_directory() {
        let (d, e) = (Path::new("/d"), Path::new("/e"));
        let [a, b, c] = ["/d/a", "/d/b", "/e/c"].map(PathBuf::from);
        let mut marks = Marks::default();

        marks.toggle(d, a.clone());
        marks.toggle(d, b.clone());
        marks.toggle(e, c.clone());
        marks.clear(d);
        assert_eq!(marks.files, HashSet::from([c.clone()]));

        assert_eq!(marks.undo(d).map(|change| change.len()), Some(2));
        assert_eq!(marks.files.len(), 3);
        assert_eq!(marks.undo(d), Some(vec![b]));
        assert_eq!(marks.undo(d), Some(vec![a]));
        assert_eq!(marks.undo(d), None);
        assert!(!marks.can_undo(d));
        // The other directory is not affected.
        assert_eq!(marks.files, HashSet::from([c]));
        assert!(marks.can_undo(e));
    }

    #[test]
    fn clearing_nothing_is_not_recorded() {
        let mut marks = Marks::default();
        marks.clear(Path::new("/d"));
        assert!(!marks.can_undo(Path::new("/d")));
    }

    #[test]
    fn undo_limit() {
        let dir = Path::new("/d");
        let mut marks = Marks::default();
        for i in 0..UNDO_LIMIT + 5 {
            marks.toggle(dir, dir.join(i.to_string()));
        }
        while marks.undo(dir).is_some() {}
        assert_eq!(marks.files.len(), 5);
    }
}
