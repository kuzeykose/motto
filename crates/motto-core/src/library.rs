//! The diagrams every project can use. Each one is a flow file in a folder of the app.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::agents::data_dir;

pub const STARTER_FLOWS: [(&str, &str); 3] = [
    ("manager", include_str!("../flows/manager.toml")),
    ("router", include_str!("../flows/router.toml")),
    ("compare", include_str!("../flows/compare.toml")),
];

/// What some starters used to say. A copy that still says it was never changed.
const EARLIER_STARTERS: [(&str, &str); 2] = [
    ("manager", include_str!("../flows/earlier/manager.toml")),
    ("router", include_str!("../flows/earlier/router.toml")),
];

fn is_earlier_starter(name: &str, text: &str) -> bool {
    EARLIER_STARTERS.contains(&(name, text))
}

/// Whether `text` is a starter as it came with the app, now or earlier.
pub(crate) fn is_starter(name: &str, text: &str) -> bool {
    STARTER_FLOWS.contains(&(name, text)) || is_earlier_starter(name, text)
}

#[derive(Clone, Debug)]
pub struct Library {
    dir: PathBuf,
}

impl Library {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The app's own folder, which the library is in.
    #[cfg(test)]
    pub(crate) fn data(&self) -> &Path {
        self.dir.parent().unwrap_or(&self.dir)
    }

    /// Where the app keeps it.
    pub fn standard() -> Self {
        Self::new(data_dir().join("diagrams"))
    }

    /// Adds the starter diagrams the first time. Later on, one that was removed stays away,
    /// and one that was never changed becomes the current version.
    pub fn prepare(&self) -> io::Result<()> {
        if !self.dir.exists() {
            fs::create_dir_all(&self.dir)?;
            for (name, source) in STARTER_FLOWS {
                fs::write(self.path(name), source)?;
            }
        }
        for (name, source) in STARTER_FLOWS {
            let path = self.path(name);
            if fs::read_to_string(&path).is_ok_and(|text| is_earlier_starter(name, &text)) {
                fs::write(path, source)?;
            }
        }
        Ok(())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.toml"))
    }

    pub fn names(&self) -> Vec<String> {
        flow_names(&self.dir)
    }

    /// Adds a diagram, under `name` or the first free name after it. Returns the name it got.
    pub fn add(&self, name: &str, source: &str) -> io::Result<String> {
        fs::create_dir_all(&self.dir)?;
        add(&self.dir, name, "toml", source)
    }

    /// Takes a diagram away, from here or from a project. It is kept in `removed`.
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let removed = self.dir.join("removed");
        fs::create_dir_all(&removed)?;
        add(&removed, &name, "toml", &fs::read_to_string(path)?)?;
        fs::remove_file(path)
    }
}

/// Writes a new file and never replaces one.
fn add(dir: &Path, name: &str, extension: &str, text: &str) -> io::Result<String> {
    for n in 1.. {
        let name = if n == 1 {
            name.to_owned()
        } else {
            format!("{name}-{n}")
        };
        let path = dir.join(format!("{name}.{extension}"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            file => return file?.write_all(text.as_bytes()).map(|()| name),
        }
    }
    unreachable!()
}

/// The flow files in a folder, without their extension.
pub(crate) fn flow_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::temporary;

    #[test]
    fn a_removed_diagram_stays_away_but_is_kept() {
        let library = temporary("library-remove").library;
        library.remove(&library.path("router")).unwrap();
        library.prepare().unwrap();
        assert_eq!(library.names(), ["compare", "manager"]);
        assert!(library.dir.join("removed/router.toml").is_file());
    }

    #[test]
    fn only_starters_that_were_never_changed_are_updated() {
        let library = temporary("library-update").library;
        let read = |name| fs::read_to_string(library.path(name)).unwrap();
        let [(_, manager), (_, router)] = EARLIER_STARTERS;
        let changed = router.replace("agent = \"grok\"", "agent = \"claude\"");
        assert_ne!(changed, router);
        fs::write(library.path("manager"), manager).unwrap();
        fs::write(library.path("router"), &changed).unwrap();
        library.prepare().unwrap();
        assert_eq!(read("manager"), STARTER_FLOWS[0].1);
        assert_eq!(read("router"), changed);

        fs::write(library.path("router"), router).unwrap();
        library.remove(&library.path("manager")).unwrap();
        library.prepare().unwrap();
        assert_eq!(read("router"), STARTER_FLOWS[1].1);
        assert!(!library.path("manager").exists());
    }

    #[test]
    fn a_new_diagram_never_replaces_one() {
        let library = temporary("library-add").library;
        assert_eq!(library.add("router", "mine").unwrap(), "router-2");
        assert_eq!(
            fs::read_to_string(library.path("router")).unwrap(),
            STARTER_FLOWS[1].1
        );
    }
}
