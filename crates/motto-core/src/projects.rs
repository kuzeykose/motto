//! The projects in the sidebar, and the one that was open last.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct Projects {
    /// Where the two lists live: `projects`, one folder per line, and `last-folder`.
    dir: PathBuf,
    folders: Vec<PathBuf>,
}

impl Projects {
    pub fn load(dir: PathBuf) -> Self {
        let folders = fs::read_to_string(dir.join("projects"))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        Self { dir, folders }
    }

    /// In the order they were added, so rows never move under the pointer.
    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    pub fn last(&self) -> Option<PathBuf> {
        let last = fs::read_to_string(self.dir.join("last-folder")).ok()?;
        (!last.trim().is_empty()).then(|| last.trim().into())
    }

    /// When another project has the same folder name, the least of its parent folders that
    /// tells the two apart, such as `alice/src`. None when the name alone is enough.
    pub fn parent_hint(&self, folder: &Path) -> Option<String> {
        let name = folder.file_name()?;
        let same: Vec<_> = self
            .folders
            .iter()
            .filter(|other| *other != folder && other.file_name() == Some(name))
            .collect();
        if same.is_empty() {
            return None;
        }
        let parents = |path: &Path| -> Vec<String> {
            path.parent()
                .into_iter()
                .flat_map(|p| p.components())
                .filter_map(|c| match c {
                    std::path::Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect()
        };
        let mine = parents(folder);
        let others: Vec<_> = same.iter().map(|other| parents(other)).collect();
        let tail = |parts: &[String], n: usize| parts[parts.len().saturating_sub(n)..].join("/");
        let most = mine
            .len()
            .max(others.iter().map(Vec::len).max().unwrap_or(0));
        let n = (1..=most)
            .find(|&n| others.iter().all(|o| tail(o, n) != tail(&mine, n)))
            .unwrap_or(most);
        let hint = tail(&mine, n);
        // Leave out the start it shares with its closest match, so a narrow row still shows where they differ.
        let shared = others
            .iter()
            .map(|o| {
                let other = tail(o, n);
                hint.chars()
                    .zip(other.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(0);
        let hint = if shared >= 4 {
            let rest: String = hint.chars().skip(shared).collect();
            format!("…{rest}")
        } else {
            hint
        };
        (!hint.is_empty()).then_some(hint)
    }

    /// Notes that a project was opened, adding it if it is new.
    pub fn opened(&mut self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(
            self.dir.join("last-folder"),
            folder.to_string_lossy().as_bytes(),
        )?;
        if self.folders.iter().any(|f| f == folder) {
            return Ok(());
        }
        self.folders.push(folder.into());
        self.save()
    }

    /// Takes a project off the list. Its folder is not touched.
    pub fn remove(&mut self, folder: &Path) -> io::Result<()> {
        self.folders.retain(|f| f != folder);
        if self.last().as_deref() == Some(folder) {
            fs::remove_file(self.dir.join("last-folder"))?;
        }
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let lines: String = self
            .folders
            .iter()
            .map(|f| format!("{}\n", f.display()))
            .collect();
        fs::write(self.dir.join("projects"), lines)
    }
}

/// True when the folder is gone, so the project cannot be opened.
pub fn is_missing(folder: &Path) -> bool {
    !folder.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::temporary;

    #[test]
    fn remembers_projects_in_order() {
        let dir = temporary("projects").folder.join("app");
        let (a, b) = (Path::new("/work/a b"), Path::new("/work/b"));
        let mut projects = Projects::load(dir.clone());
        assert!(projects.folders().is_empty());
        assert_eq!(projects.last(), None);
        for folder in [a, b, a] {
            projects.opened(folder).unwrap();
        }

        let mut again = Projects::load(dir.clone());
        assert_eq!(again.folders(), [a, b]);
        assert_eq!(again.last().as_deref(), Some(a));

        again.remove(a).unwrap();
        let again = Projects::load(dir);
        assert_eq!(again.folders(), [b]);
        assert_eq!(again.last(), None);
    }

    #[test]
    fn parent_hint_tells_same_names_apart() {
        let mut projects = Projects::load(temporary("parents").folder.join("app"));
        for folder in [
            "/work/alice/src/app",
            "/work/bob/src/app/",
            "/a/app",
            "/c/other",
            "/",
        ] {
            projects.opened(Path::new(folder)).unwrap();
        }
        let hint = |f: &str| projects.parent_hint(Path::new(f));
        assert_eq!(hint("/work/alice/src/app").as_deref(), Some("alice/src"));
        assert_eq!(hint("/work/bob/src/app/").as_deref(), Some("bob/src"));
        assert_eq!(hint("/a/app").as_deref(), Some("a"));
        assert_eq!(hint("/c/other"), None);
        // A root folder has no name and no parent. It must not panic.
        assert_eq!(hint("/"), None);
    }

    #[test]
    fn parent_hint_drops_a_shared_start() {
        let mut projects = Projects::load(temporary("shared").folder.join("app"));
        for folder in [
            "/w/client-project-alpha/app",
            "/w/client-project-beta/app",
            "/w/unrelated/app",
        ] {
            projects.opened(Path::new(folder)).unwrap();
        }
        let hint = |f: &str| projects.parent_hint(Path::new(f)).unwrap();
        assert_eq!(hint("/w/client-project-alpha/app"), "…alpha");
        assert_eq!(hint("/w/client-project-beta/app"), "…beta");
        assert_eq!(hint("/w/unrelated/app"), "unrelated");
    }

    #[test]
    fn finds_missing_folders() {
        let folder = temporary("missing").folder;
        assert!(!is_missing(&folder));
        assert!(is_missing(&folder.join("gone")));
    }
}
