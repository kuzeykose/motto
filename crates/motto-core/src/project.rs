//! A project is any folder. Motto keeps its own files in `.motto` inside it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::library::{self, Library, STARTER_FLOWS};

const STARTER_CONTEXT: &str = "\
# Shared context

Every agent reads this before each task. Write what they should all know:

- What this project is, and who it is for
- Decisions you have made, and why
- Rules to follow
";

#[derive(Clone, Debug)]
pub struct Project {
    pub folder: PathBuf,
    /// Where agents work: the folder itself, or a chat's own worktree of it.
    pub files: PathBuf,
    pub library: Library,
}

/// Tells a copy that was asked for from the ones every project used to get.
const COPIED: &str = "# This project's own copy of a library diagram.\n";

impl Project {
    /// Opens a folder, adding the starter files the first time.
    pub fn open(folder: &Path) -> io::Result<Self> {
        Self::open_with(folder, Library::standard())
    }

    pub fn open_with(folder: &Path, library: Library) -> io::Result<Self> {
        let folder = folder.canonicalize()?;
        let project = Self {
            files: folder.clone(),
            folder,
            library,
        };
        project.library.prepare()?;
        if !project.dir().exists() {
            fs::create_dir_all(project.flows_dir())?;
            fs::write(project.context_path(), STARTER_CONTEXT)?;
            fs::write(project.dir().join(".gitignore"), "runs/\njournal.md\n")?;
        }
        fs::create_dir_all(project.flows_dir())?;
        // Projects used to get their own copies of the starters. One that was never changed
        // would hide the library's.
        for (name, _) in STARTER_FLOWS {
            let own = project.own_flow_path(name);
            if project.library.path(name).exists()
                && fs::read_to_string(&own).is_ok_and(|text| library::is_starter(name, &text))
            {
                fs::remove_file(own)?;
            }
        }
        Ok(project)
    }

    /// The same project, with its agents working somewhere else.
    pub fn working_in(&self, files: PathBuf) -> Self {
        Self {
            files,
            ..self.clone()
        }
    }

    pub fn in_worktree(&self) -> bool {
        self.files != self.folder
    }

    pub fn name(&self) -> String {
        self.folder
            .file_name()
            .map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
    }

    fn dir(&self) -> PathBuf {
        self.folder.join(".motto")
    }

    fn flows_dir(&self) -> PathBuf {
        self.dir().join("flows")
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.dir().join("runs")
    }

    /// Where chats get their own copies of the project.
    pub fn worktrees_dir(&self) -> PathBuf {
        self.dir().join("worktrees")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.dir().join("journal.md")
    }

    pub fn context_path(&self) -> PathBuf {
        self.dir().join("CONTEXT.md")
    }

    pub fn own_flow_path(&self, name: &str) -> PathBuf {
        self.flows_dir().join(format!("{name}.toml"))
    }

    /// The project's own diagram of that name, else the library's.
    pub fn flow_path(&self, name: &str) -> PathBuf {
        let (own, shared) = (self.own_flow_path(name), self.library.path(name));
        if !own.exists() && shared.exists() {
            shared
        } else {
            own
        }
    }

    /// What only the agents of one flow read, in this project.
    fn flow_context_path(&self, flow: &str) -> PathBuf {
        self.flows_dir().join(format!("{flow}.md"))
    }

    pub fn flow_context(&self, flow: &str) -> String {
        fs::read_to_string(self.flow_context_path(flow)).unwrap_or_default()
    }

    /// Saves a flow's context. An empty one leaves no file behind.
    pub fn set_flow_context(&self, flow: &str, text: &str) -> io::Result<()> {
        let path = self.flow_context_path(flow);
        if !text.trim().is_empty() {
            return fs::write(path, text);
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// The diagrams that only this project has.
    pub fn own_flow_names(&self) -> Vec<String> {
        library::flow_names(&self.flows_dir())
    }

    /// Every diagram this project can use: its own and the library's.
    pub fn flow_names(&self) -> Vec<String> {
        let mut names = self.own_flow_names();
        names.extend(self.library.names());
        names.sort();
        names.dedup();
        names
    }

    /// Gives one of this project's diagrams to every project. Returns the name it got.
    pub fn move_to_library(&self, name: &str) -> io::Result<String> {
        let own = self.own_flow_path(name);
        let source = fs::read_to_string(&own)?;
        let source = source.strip_prefix(COPIED).unwrap_or(&source);
        let new = self.library.add(name, source)?;
        fs::remove_file(own)?;
        if new != name {
            let context = self.flow_context(name);
            self.set_flow_context(&new, &context)?;
            self.set_flow_context(name, "")?;
        }
        Ok(new)
    }

    /// Gives this project its own copy of a library diagram, which it uses from then on.
    pub fn copy_from_library(&self, name: &str) -> io::Result<()> {
        let source = fs::read_to_string(self.library.path(name))?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.own_flow_path(name))?;
        io::Write::write_all(&mut file, format!("{COPIED}{source}").as_bytes())
    }

    pub fn context(&self) -> String {
        fs::read_to_string(self.context_path()).unwrap_or_default()
    }

    /// Puts the shared context, then the flow's own, in front of a task.
    pub fn brief(&self, flow: &str, task: &str) -> String {
        let flow_context = match self.flow_context(flow).trim() {
            "" => String::new(),
            text => format!("<flow_context>\n{text}\n</flow_context>\n\n"),
        };
        // Runs are only kept in the project itself.
        let home = match self.in_worktree() {
            true => format!("{}/", self.folder.display()),
            false => String::new(),
        };
        let journal = if self.journal_path().exists() {
            format!(
                "\nEarlier work is listed in {home}.motto/journal.md, with full results in \
                 {home}.motto/runs/. Read them when they would help."
            )
        } else {
            String::new()
        };
        let place = if self.in_worktree() {
            " This folder is a git worktree made for this conversation. Change files here only, \
             and leave its branch as it is."
        } else {
            ""
        };
        format!(
            "<shared_context>\n{}\n</shared_context>\n\n{flow_context}\
             You are one of several agents working in this folder. Nobody can answer questions \
             while you work, so make sensible choices and state them.{place}{journal}\n\n{task}",
            self.context().trim(),
        )
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn temporary(name: &str) -> Project {
        let folder = std::env::temp_dir().join(format!("motto-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Project::open_with(&folder, Library::new(folder.join("library"))).unwrap()
    }

    #[test]
    fn opening_twice_keeps_edits() {
        let project = temporary("open");
        assert_eq!(project.flow_names(), ["compare", "manager", "router"]);
        fs::write(project.context_path(), "mine").unwrap();
        fs::write(project.own_flow_path("mine"), "x").unwrap();
        let again = Project::open_with(&project.folder, project.library.clone()).unwrap();
        assert_eq!(again.flow_names(), ["compare", "manager", "mine", "router"]);
        assert!(again.brief("router", "do it").contains("mine"));
    }

    #[test]
    fn a_flow_context_reaches_only_its_own_flow() {
        let project = temporary("flow-context");
        project
            .set_flow_context("router", "Answer in French")
            .unwrap();
        let brief = project.brief("router", "do it");
        let at = |text: &str| brief.find(text).unwrap();
        assert!(at("</shared_context>") < at("Answer in French"));
        assert!(at("Answer in French") < at("do it"));
        assert!(!project.brief("manager", "do it").contains("flow_context"));
        assert_eq!(project.flow_names(), ["compare", "manager", "router"]);

        project.set_flow_context("router", "  \n").unwrap();
        project.set_flow_context("router", "").unwrap();
        assert!(!project.brief("router", "do it").contains("flow_context"));
    }

    #[test]
    fn old_copies_of_the_starters_make_way_unless_they_were_changed() {
        let project = temporary("starters");
        let source = |name| STARTER_FLOWS.iter().find(|(n, _)| *n == name).unwrap().1;
        fs::write(project.own_flow_path("router"), source("router")).unwrap();
        let changed = format!("# mine\n{}", source("compare"));
        fs::write(project.own_flow_path("compare"), &changed).unwrap();
        let project = Project::open_with(&project.folder, project.library.clone()).unwrap();
        assert_eq!(project.own_flow_names(), ["compare"]);
        assert_eq!(project.flow_path("router"), project.library.path("router"));
        let used = fs::read_to_string(project.flow_path("compare")).unwrap();
        assert_eq!(used, changed);
    }

    #[test]
    fn diagrams_move_between_a_project_and_the_library() {
        let project = temporary("move");
        fs::write(project.own_flow_path("feature"), "a").unwrap();
        assert_eq!(project.move_to_library("feature").unwrap(), "feature");
        assert!(project.own_flow_names().is_empty());
        assert_eq!(
            project.flow_path("feature"),
            project.library.path("feature")
        );

        project.copy_from_library("feature").unwrap();
        assert!(project.copy_from_library("feature").is_err());
        // A copy someone asked for is not one of the old copies that make way.
        project.copy_from_library("router").unwrap();
        let project = Project::open_with(&project.folder, project.library.clone()).unwrap();
        assert_eq!(project.own_flow_names(), ["feature", "router"]);
        project.set_flow_context("feature", "notes").unwrap();
        // The name is taken now, so it gets another, and its context goes along.
        assert_eq!(project.move_to_library("feature").unwrap(), "feature-2");
        assert_eq!(project.flow_context("feature-2"), "notes");
        let source = fs::read_to_string(project.library.path("feature-2")).unwrap();
        assert_eq!(source, "a");
        assert_eq!(project.flow_context("feature"), "");
    }
}
