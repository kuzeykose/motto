//! What a turn changed in the project folder: which files, and how many lines.
//!
//! The folder is compared as it was before and after, so changes made by commands count too.
//! Git does the work, with a repository of our own next to the runs. The project's own
//! repository, if it has one, is never touched, and its ignored files stay ignored.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::project::Project;
use crate::repository;

/// Lines added to and removed from one file. Both are 0 for a file that is not text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// From the project folder.
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

/// A folder too large to compare in this time is left alone.
const LIMIT: Duration = Duration::from_secs(15);
const PATIENCE: Duration = Duration::from_secs(180);
/// How long a folder that was too large is not tried again.
const REST: Duration = Duration::from_secs(24 * 60 * 60);

/// Never worth showing, also where no `.gitignore` says so.
const IGNORED: &str = "\
/.motto/runs/
/.motto/worktrees/
/.motto/journal.md
.DS_Store
node_modules/
target/
.venv/
venv/
__pycache__/
DerivedData/
";

/// Remembers the folder as it was.
pub struct Watch {
    git: Git,
    before: String,
    /// Where the changes themselves go.
    pub patch: PathBuf,
}

impl Watch {
    /// `None` when git is missing or the folder is too large.
    pub fn start(project: &Project, patch: PathBuf) -> Option<Self> {
        let repository = project.runs_dir().join(".changes");
        let slow = repository.join("too-large");
        let rests = fs::metadata(&slow)
            .and_then(|m| m.modified())
            .is_ok_and(|then| then.elapsed().is_ok_and(|age| age < REST));
        if rests {
            return None;
        }
        let git = Git::open(project, patch.with_extension("index")).ok()?;
        let before = match git.snapshot() {
            Ok(tree) => tree,
            Err(e) => {
                if e.kind() == io::ErrorKind::TimedOut {
                    let _ = fs::write(slow, "");
                }
                return None;
            }
        };
        git.remember();
        Some(Self { git, before, patch })
    }

    /// What is different now. Writes the lines themselves to `patch`.
    pub fn changes(&self) -> io::Result<Vec<Change>> {
        let after = self.git.snapshot()?;
        let trees = [self.before.as_str(), &after];
        let diff = ["diff", "--no-renames", "--no-ext-diff", "--no-textconv"];
        let counts = self
            .git
            .text(&[&diff[..], &["--numstat", "-z"], &trees].concat())?;
        let changes: Vec<_> = counts.split('\0').filter_map(read_count).collect();
        if changes.is_empty() {
            let _ = fs::remove_file(&self.patch);
            let _ = fs::remove_file(record_path(&self.patch));
        } else {
            let output = format!("--output={}", self.patch.display());
            self.git
                .run(&[&diff[..], &["--no-color", "--patch", &output], &trees].concat())?;
            let record = Record {
                before: self.before.clone(),
                after,
                undone: BTreeSet::new(),
            };
            record.save(&self.patch)?;
        }
        Ok(changes)
    }
}

/// Each folder has its own, since git recognizes files by more than their content.
pub(crate) fn last_index(project: &Project) -> PathBuf {
    let name = match project.in_worktree() {
        true => format!("last-index-{}", short_hash(&project.files)),
        false => "last-index".into(),
    };
    project.runs_dir().join(".changes").join(name)
}

/// The same for the same path, also in later versions of the app.
pub(crate) fn short_hash(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{:08x}", (hash ^ (hash >> 32)) as u32)
}

fn record_path(patch: &Path) -> PathBuf {
    patch.with_extension("json")
}

/// The folder before and after a turn, as names in our repository.
#[derive(Serialize, Deserialize)]
pub(crate) struct Record {
    pub before: String,
    pub after: String,
    /// The files that were put back as they were.
    pub undone: BTreeSet<String>,
}

impl Record {
    pub fn read(patch: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(record_path(patch)).ok()?).ok()
    }

    pub fn save(&self, patch: &Path) -> io::Result<()> {
        fs::write(record_path(patch), serde_json::to_vec(self)?)
    }
}

/// Our own repository, which looks at the project's files.
pub(crate) struct Git {
    pub folder: PathBuf,
    repository: PathBuf,
    /// The index the last look at this folder left behind.
    last: PathBuf,
    limit: Duration,
    /// Used once, since chats can work at the same time.
    index: PathBuf,
}

impl Git {
    pub fn open(project: &Project, index: PathBuf) -> io::Result<Self> {
        let git = Self {
            folder: project.files.clone(),
            repository: project.runs_dir().join(".changes"),
            last: last_index(project),
            limit: LIMIT,
            index,
        };
        if !git.repository.join("HEAD").is_file() {
            git.run(&["init", "--quiet"])?;
        }
        let info = git.repository.join("info");
        fs::create_dir_all(&info)?;
        let own = fs::read_to_string(project.folder.join(".git/info/exclude"));
        fs::write(
            info.join("exclude"),
            format!("{IGNORED}{}", own.unwrap_or_default()),
        )?;
        // Files are kept byte for byte, so that undoing gives back exactly what was there.
        fs::write(
            info.join("attributes"),
            "* -text -filter -ident -working-tree-encoding\n",
        )?;
        // Starting from the last index, only files that changed since are read.
        let _ = fs::copy(&git.last, &git.index);
        Ok(git)
    }

    /// For work the person asked for and waits for.
    pub fn patient(mut self) -> Self {
        self.limit = PATIENCE;
        self
    }

    /// Makes the next look at this folder faster.
    pub fn remember(&self) {
        let _ = fs::copy(&self.index, &self.last);
    }

    /// The name git gives to the folder as it is now.
    pub fn snapshot(&self) -> io::Result<String> {
        // A file that cannot be read is skipped, which git reports as a failure.
        match self.run(&["add", "--all", "--ignore-errors", "."]) {
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(e),
            _ => {}
        }
        // Files that the project's own repository has count, also when a rule ignores them.
        let rules = self.repository.join("info/exclude");
        let rules = format!("--exclude-from={}", rules.display());
        let list = [
            "ls-files",
            "--cached",
            "--ignored",
            "--exclude-standard",
            &rules,
            "-z",
        ];
        let own = repository::git(&self.folder, &list).unwrap_or_default();
        let own: Vec<_> = own
            .split('\0')
            .filter(|path| !path.is_empty() && !path.starts_with(".motto/"))
            .filter(|path| fs::symlink_metadata(self.folder.join(path)).is_ok())
            .collect();
        for some in own.chunks(200) {
            self.run(&[&["add", "--force", "--"], some].concat())?;
        }
        Ok(self.text(&["write-tree"])?.trim().to_owned())
    }

    pub fn text(&self, arguments: &[&str]) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&self.run(arguments)?).into_owned())
    }

    pub fn run(&self, arguments: &[&str]) -> io::Result<Vec<u8>> {
        match self.ask(arguments)? {
            (0, bytes) => Ok(bytes),
            _ => Err(io::Error::other("git failed")),
        }
    }

    /// The exit code, and what git wrote.
    pub fn ask(&self, arguments: &[&str]) -> io::Result<(i32, Vec<u8>)> {
        let output = self.index.with_extension("output");
        let mut command = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let mut child = command
            .args(["-c", "core.quotepath=off", "-c", "core.fsmonitor=false"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.autocrlf=false",
            ])
            .args(["-c", "core.bare=false", "-c", "gc.auto=0"])
            .args(arguments)
            .current_dir(&self.folder)
            .env("GIT_DIR", &self.repository)
            .env("GIT_WORK_TREE", &self.folder)
            .env("GIT_INDEX_FILE", &self.index)
            .env("GIT_LITERAL_PATHSPECS", "1")
            .stdin(Stdio::null())
            // To a file, since a full pipe would block git while we wait for it.
            .stdout(File::create(&output)?)
            .stderr(Stdio::null())
            .spawn()?;
        let begun = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if begun.elapsed() > self.limit {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(self.index.with_extension("index.lock"));
                let _ = fs::remove_file(&output);
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let bytes = fs::read(&output);
        let _ = fs::remove_file(&output);
        Ok((status.code().unwrap_or(255), bytes?))
    }
}

impl Drop for Git {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.index);
    }
}

/// Reads `added<tab>removed<tab>path`. Git writes `-` for files that are not text.
pub(crate) fn read_count(line: &str) -> Option<Change> {
    let mut parts = line.splitn(3, '\t');
    let mut number = || parts.next().map(|n| n.trim().parse().unwrap_or(0));
    let (added, removed) = (number()?, number()?);
    Some(Change {
        added,
        removed,
        path: parts.next()?.to_owned(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    /// Lines were left out before this one.
    Gap,
    Same,
    Added,
    Removed,
}

/// The changed lines of one file, with the lines around them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileDiff {
    pub new: bool,
    pub deleted: bool,
    /// What kind of line, its number in the file, and its text.
    pub lines: Vec<(Line, usize, String)>,
}

/// Reads the file that [`Watch::changes`] wrote: one entry for each change, in that order.
pub fn read_patch(path: &Path) -> io::Result<Vec<FileDiff>> {
    let bytes = fs::read(path)?;
    Ok(parse(&String::from_utf8_lossy(&bytes)))
}

pub(crate) fn parse(patch: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = vec![];
    // The next line's number before and after. `None` above a file's first lines.
    let mut at: Option<(usize, usize)> = None;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            files.push(FileDiff::default());
            at = None;
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if let Some(range) = line.strip_prefix("@@ -") {
            let mut starts = range.splitn(2, " +").map(|part| {
                let digits = part.split([',', ' ']).next().unwrap_or_default();
                digits.parse::<usize>().unwrap_or(1)
            });
            let old = starts.next().unwrap_or(1);
            let new = starts.next().unwrap_or(1);
            if at.is_some() || new > 1 {
                file.lines.push((Line::Gap, new, String::new()));
            }
            at = Some((old, new));
            continue;
        }
        let Some((old, new)) = &mut at else {
            file.new |= line.starts_with("new file");
            file.deleted |= line.starts_with("deleted file");
            continue;
        };
        let text = line.get(1..).unwrap_or_default().to_owned();
        match line.as_bytes().first() {
            Some(b'+') => {
                file.lines.push((Line::Added, *new, text));
                *new += 1;
            }
            Some(b'-') => {
                file.lines.push((Line::Removed, *old, text));
                *old += 1;
            }
            Some(b' ') => {
                file.lines.push((Line::Same, *new, text));
                *old += 1;
                *new += 1;
            }
            // `\ No newline at end of file`
            _ => {}
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::temporary;

    #[test]
    fn counts_lines_and_shows_them() {
        let project = temporary("changes");
        let write = |name: &str, text: &str| fs::write(project.folder.join(name), text).unwrap();
        fs::create_dir_all(project.runs_dir()).unwrap();
        write(".gitignore", "secret\n");
        write("edit.txt", "one\ntwo\nthree\n");
        write("gone.txt", "bye\n");
        write("same.txt", "same\n");
        let patch = project.runs_dir().join("changes-1.diff");
        let watch = Watch::start(&project, patch.clone()).unwrap();
        assert_eq!(watch.changes().unwrap(), []);
        assert!(!patch.exists());

        write("edit.txt", "one\n2\nthree\nfour\n");
        write("a new.txt", "-- x\n");
        write("secret", "hidden");
        fs::write(project.runs_dir().join("noise"), "x").unwrap();
        fs::remove_file(project.folder.join("gone.txt")).unwrap();
        let change = |path: &str, added, removed| Change {
            path: path.into(),
            added,
            removed,
        };
        let expected = [
            change("a new.txt", 1, 0),
            change("edit.txt", 2, 1),
            change("gone.txt", 0, 1),
        ];
        assert_eq!(watch.changes().unwrap(), expected);
        let files = read_patch(&patch).unwrap();
        assert_eq!(files.len(), 3);
        assert!(files[0].new && files[2].deleted);
        let lines = |file: &FileDiff| -> Vec<(Line, usize, String)> { file.lines.clone() };
        assert_eq!(lines(&files[0]), [(Line::Added, 1, "-- x".into())]);
        assert_eq!(
            lines(&files[1]),
            [
                (Line::Same, 1, "one".into()),
                (Line::Removed, 2, "two".into()),
                (Line::Added, 2, "2".into()),
                (Line::Same, 3, "three".into()),
                (Line::Added, 4, "four".into()),
            ]
        );
        // The next turn starts from here, and nothing is left behind in the project.
        drop(watch);
        let next = Watch::start(&project, patch).unwrap();
        assert_eq!(next.changes().unwrap(), []);
        assert!(!project.folder.join(".git").exists());
    }

    #[test]
    fn leaves_the_projects_own_repository_alone() {
        let project = temporary("changes-own");
        fs::create_dir_all(project.runs_dir()).unwrap();
        let git = |arguments: &[&str]| {
            let output = Command::new("git")
                .args(arguments)
                .current_dir(&project.folder)
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "--quiet"]);
        fs::write(project.folder.join("a.txt"), "a\n").unwrap();
        git(&["add", "a.txt"]);
        let before = git(&["status", "--porcelain"]);
        let objects = git(&["count-objects"]);
        let watch = Watch::start(&project, project.runs_dir().join("c.diff")).unwrap();
        fs::write(project.folder.join("a.txt"), "b\n").unwrap();
        assert_eq!(watch.changes().unwrap().len(), 1);
        fs::write(project.folder.join("a.txt"), "a\n").unwrap();
        assert_eq!(git(&["status", "--porcelain"]), before);
        assert_eq!(git(&["count-objects"]), objects);
    }
}
