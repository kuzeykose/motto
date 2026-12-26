//! A chat's own copy of the project: a git worktree on its own branch.
//!
//! It starts with everything that is in the project, committed or not, and with a copy of the
//! ignored files, so that the project runs there. Its work comes back as changes to the files.
//! Removing one keeps what it takes to make it again, so a chat can always go on.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::changes::{Git, Record, last_index};
use crate::history;
use crate::project::Project;
use crate::repository::git;
use crate::undo::{self, Files, MINE, Stop, carry, different, were};

/// Saved in the chat's folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Worktree {
    pub branch: String,
    /// The folder that git made.
    pub top: PathBuf,
    /// The project in it, which is further down when the repository starts above the project.
    pub files: PathBuf,
    /// The files that the project and the worktree last had in common.
    base: String,
    /// The commit to start from when it has to be made again.
    commit: String,
    /// Files that hold both versions, until someone picks.
    #[serde(default)]
    mixed: Vec<String>,
    /// The files as they were when it was removed.
    #[serde(default)]
    kept: Option<String>,
}

/// Only one thing at a time changes worktrees, so none sees another's work half done.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn record_path(run: &Path) -> PathBuf {
    run.join("worktree.json")
}

impl Worktree {
    fn save(&self, run: &Path) -> Result<(), String> {
        serde_json::to_vec_pretty(self)
            .map_err(io::Error::from)
            .and_then(|text| fs::write(record_path(run), text))
            .map_err(|e| format!("The worktree could not be noted down: {e}"))
    }

    pub fn is_removed(&self) -> bool {
        self.kept.is_some()
    }
}

/// The worktree of a saved chat, by the chat's folder.
pub fn of(run: &Path) -> Option<Worktree> {
    serde_json::from_slice(&fs::read(record_path(run)).ok()?).ok()
}

/// Why chats in this project cannot have worktrees. `None` when they can.
pub fn problem(project: &Project) -> Option<&'static str> {
    if git(&project.folder, &["rev-parse", "--show-toplevel"]).is_err() {
        Some("Worktrees need a project with a git repository")
    } else if git(&project.folder, &["rev-parse", "--verify", "HEAD"]).is_err() {
        Some("Worktrees need at least one commit in the project")
    } else {
        None
    }
}

/// Makes the folder for a project's worktrees, inside the project where they are easy to find.
/// Older chats may still have theirs in the app's own folder.
fn home(project: &Project) -> Result<PathBuf, String> {
    let home = project.worktrees_dir();
    let make = || {
        fs::create_dir_all(&home)?;
        // The folder ignores itself, so the project's own ignore files stay as they are.
        fs::write(home.join(".gitignore"), "*\n")?;
        // Git tells the real path later on, so that is the one to remember.
        home.canonicalize()
    };
    make().map_err(|e| format!("Could not make {}: {e}", home.display()))
}

/// A short name for a branch and a folder.
fn slug(request: &str) -> String {
    let mut slug = String::new();
    for c in request.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 32 {
            // Not in the middle of a word, if there is another way.
            if let Some((start, _)) = slug.rsplit_once('-').filter(|(s, _)| s.len() > 12) {
                slug.truncate(start.len());
            }
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "chat" } else { slug }.to_owned()
}

fn unreadable(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::TimedOut => "The folder is too large to compare in time.".into(),
        _ => format!("The files could not be read: {e}"),
    }
}

/// Our own look at a folder of the project. `name` keeps looks at the same time apart.
fn look(project: &Project, run: &Path, name: &str) -> Result<Git, String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    Git::open(project, run.join(format!("{name}-{n}.index")))
        .map(Git::patient)
        .map_err(unreadable)
}

fn snapshot(git: &Git) -> Result<String, String> {
    let tree = git.snapshot().map_err(unreadable)?;
    git.remember();
    Ok(tree)
}

fn read(git: &Git, tree: &str) -> Result<Files, String> {
    undo::files(git, tree).map_err(unreadable)
}

/// Makes the worktree's files those of `tree`, whatever git put there.
fn fill(project: &Project, run: &Path, place: &Worktree, tree: &str) -> Result<(), String> {
    fs::create_dir_all(&place.files).map_err(|e| e.to_string())?;
    let look = look(&project.working_in(place.files.clone()), run, "fill")?;
    let now = snapshot(&look)?;
    let (from, to) = (read(&look, &now)?, read(&look, tree)?);
    // A repository inside this one stays empty, like git leaves it.
    let nested = |path: &String| {
        let kinds = [from.get(path), to.get(path)];
        kinds.into_iter().flatten().any(|f| f.0 == "160000")
    };
    let paths: Vec<_> = different(&from, &to)
        .into_iter()
        .filter(|path| !nested(path))
        .collect();
    match carry(&look, &run.join("fill"), &now, [&now, tree], &paths) {
        Ok(()) => {}
        Err(Stop::Failed(problem)) => return Err(problem),
        Err(Stop::Clash(files)) => return Err(format!("{} in the way.", were(&files))),
    }
    // From here on the same files count in both places, whatever is ignored.
    look.run(&["read-tree", tree]).map_err(unreadable)?;
    look.remember();
    Ok(())
}

/// Not worth taking along, or wrong in another place: a Python environment points back to the
/// folder it was made in, so tests would run the project's code instead of the worktree's.
const LEFT_BEHIND: [&str; 5] = [".motto", ".DS_Store", ".venv", "venv", "worktrees"];
/// The largest file that is copied when the disk cannot share it.
const SMALL: u64 = 1_000_000;

/// Copies the ignored files. They share their space on the disk until they change.
fn take_ignored(from: &Path, to: &Path) {
    let list = [
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ];
    let list = git(from, &list).unwrap_or_default();
    for path in list.split('\0').filter(|path| !path.is_empty()) {
        let path = Path::new(path.trim_end_matches('/'));
        let skip =
            |part: std::path::Component| LEFT_BEHIND.iter().any(|name| part.as_os_str() == *name);
        let (old, new) = (from.join(path), to.join(path));
        if path.components().any(skip) || fs::symlink_metadata(&new).is_ok() {
            continue;
        }
        if let Some(parent) = new.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let small = |m: fs::Metadata| m.is_file() && m.len() <= SMALL;
        if !clone(&old, &new) && fs::symlink_metadata(&old).is_ok_and(small) {
            let _ = fs::copy(&old, &new);
        }
    }
}

/// A file or a whole folder, in one step. Only works within one disk.
fn clone(from: &Path, to: &Path) -> bool {
    let text = |path: &Path| CString::new(path.as_os_str().as_bytes());
    let (Ok(from), Ok(to)) = (text(from), text(to)) else {
        return false;
    };
    const NO_FOLLOW: u32 = 1;
    // SAFETY: both are valid strings that outlive the call.
    unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), NO_FOLLOW) == 0 }
}

/// A branch and a folder that are not there yet, named after `request`.
fn free(project: &Project, request: &str) -> Result<(String, PathBuf), String> {
    let taken = |branch: &str| {
        let name = format!("refs/heads/{branch}");
        git(&project.folder, &["show-ref", "--verify", "--quiet", &name]).is_ok()
    };
    // Git cannot have both a branch `motto` and a branch `motto/x`.
    let start = if taken("motto") { "motto-" } else { "motto/" };
    let home = home(project)?;
    let slug = slug(request);
    Ok((1..)
        .map(|n| match n {
            1 => slug.clone(),
            n => format!("{slug}-{n}"),
        })
        .map(|name| (format!("{start}{name}"), home.join(name)))
        .find(|(branch, top)| !taken(branch) && fs::symlink_metadata(top).is_err())
        .expect("there is always a free number"))
}

/// Makes a worktree for a new chat.
pub fn create(project: &Project, run: &Path, request: &str) -> Result<Worktree, String> {
    let _alone = alone();
    if let Some(problem) = problem(project) {
        return Err(format!("{problem}."));
    }
    let answer = |arguments: &[&str]| -> Result<String, String> {
        Ok(git(&project.folder, arguments)?.trim_end().to_owned())
    };
    let commit = answer(&["rev-parse", "HEAD"])?;
    let prefix = answer(&["rev-parse", "--show-prefix"])?;
    let (branch, top) = free(project, request)?;
    let base = snapshot(&look(project, run, "project")?)?;
    let mut place = Worktree {
        // Without the slash at the end, or paths would not compare.
        files: top.join(&prefix).components().collect(),
        branch,
        top,
        base,
        commit,
        mixed: vec![],
        kept: None,
    };
    let path = place.top.to_string_lossy().into_owned();
    let add = [
        "worktree",
        "add",
        "--quiet",
        "-b",
        &place.branch,
        &path,
        &place.commit,
    ];
    git(&project.folder, &add).map_err(|e| format!("Git could not make a worktree: {e}"))?;
    let filled = fill(project, run, &place, &place.base).and_then(|()| {
        take_ignored(&project.folder, &place.files);
        // What could not be taken along, such as a nested repository, is not the chat's work.
        let look = look(&project.working_in(place.files.clone()), run, "worktree")?;
        place.base = snapshot(&look)?;
        place.save(run)
    });
    if let Err(problem) = filled {
        // Made a moment ago, so nobody's work is in it.
        let _ = git(&project.folder, &["worktree", "remove", "--force", &path]);
        let _ = git(&project.folder, &["branch", "-D", &place.branch]);
        return Err(format!("The worktree could not be made. {problem}"));
    }
    Ok(place)
}

/// The worktree a saved chat goes on in, made again if it was removed.
/// `None` for a chat that works in the project itself.
pub fn enter(project: &Project, run: &Path) -> Result<Option<Worktree>, String> {
    if of(run).is_none() {
        return Ok(None);
    }
    let _alone = alone();
    let Some(mut place) = of(run) else {
        return Ok(None);
    };
    if place.kept.is_none() && place.files.is_dir() {
        return Ok(Some(place));
    }
    let tree = place
        .kept
        .clone()
        .or_else(|| last_seen(run))
        .unwrap_or_else(|| place.base.clone());
    if !place.top.exists() {
        // Git may still know it. Pruning would also forget others that are on a disk which is
        // not connected right now.
        let _ = remove_folder(project, &place.top, true);
    }
    let path = place.top.to_string_lossy().into_owned();
    let name = format!("refs/heads/{}", place.branch);
    let exists = git(&project.folder, &["show-ref", "--verify", "--quiet", &name]).is_ok();
    let add: Vec<&str> = match exists {
        true => vec!["worktree", "add", "--quiet", &path, &place.branch],
        false => vec![
            "worktree",
            "add",
            "--quiet",
            "-b",
            &place.branch,
            &path,
            &place.commit,
        ],
    };
    git(&project.folder, &add)
        .map_err(|e| format!("Git could not make this chat's worktree again: {e}"))?;
    fill(project, run, &place, &tree)?;
    take_ignored(&project.folder, &place.files);
    place.kept = None;
    place.save(run)?;
    Ok(Some(place))
}

/// Gives the chat in the folder `to` a worktree with the same files and commits as the one of
/// the chat in `from`, if that has one. The first one stays as it is.
pub fn fork(project: &Project, from: &Path, to: &Path, request: &str) -> Result<(), String> {
    if of(from).is_none() {
        return Ok(());
    }
    let place = {
        let _alone = alone();
        let old = of(from).ok_or("This chat has no worktree.")?;
        let there = old.kept.is_none() && old.files.is_dir();
        let kept = match there {
            true => snapshot(&look(
                &project.working_in(old.files.clone()),
                to,
                "worktree",
            )?)?,
            false => old
                .kept
                .clone()
                .or_else(|| last_seen(from))
                .unwrap_or_else(|| old.base.clone()),
        };
        let commit = match there {
            true => git(&old.top, &["rev-parse", "HEAD"])?.trim().to_owned(),
            false => old.commit.clone(),
        };
        let (branch, top) = free(project, request)?;
        let inside = old.files.strip_prefix(&old.top).unwrap_or(Path::new(""));
        let place = Worktree {
            files: top.join(inside).components().collect(),
            branch,
            top,
            base: old.base,
            commit,
            mixed: old.mixed,
            // As if it had been removed, so that it is made from these files.
            kept: Some(kept),
        };
        place.save(to)?;
        place
    };
    enter(project, to).map(|_| ()).inspect_err(|_| {
        // Made a moment ago, so nobody's work is in it.
        let _ = remove_folder(project, &place.top, true);
        let _ = git(&project.folder, &["branch", "-D", &place.branch]);
    })
}

/// The files after the chat's last turn that changed any. For a worktree that someone
/// deleted without asking Motto.
fn last_seen(run: &Path) -> Option<String> {
    let turn = |path: &PathBuf| -> Option<u32> {
        let name = path.file_stem()?.to_str()?;
        name.strip_prefix("changes-")?.parse().ok()
    };
    let patches = fs::read_dir(run).ok()?.flatten().map(|file| file.path());
    let last = patches
        .filter(|path| path.extension().is_some_and(|e| e == "diff"))
        .max_by_key(turn)?;
    let record = Record::read(&last)?;
    // Later undoing is not in there, so what was undone would come back unnoticed.
    record.undone.is_empty().then_some(record.after)
}

/// What a worktree has that the project does not, as seen from the project.
struct Work {
    project: Git,
    /// The project's files, and the worktree's.
    trees: [String; 2],
    paths: Vec<String>,
}

fn work(project: &Project, run: &Path, place: &Worktree) -> Result<Work, String> {
    let ours = look(project, run, "project")?;
    let now = snapshot(&ours)?;
    let theirs = match &place.kept {
        Some(tree) => tree.clone(),
        None => {
            let project = project.working_in(place.files.clone());
            snapshot(&look(&project, run, "worktree")?)?
        }
    };
    let (base, here, there) = (
        read(&ours, &place.base)?,
        read(&ours, &now)?,
        read(&ours, &theirs)?,
    );
    // Ignoring a file is not removing it, so one that is still there stays in the project.
    let ignored = |path: &String| {
        !there.contains_key(path)
            && place.kept.is_none()
            && fs::symlink_metadata(place.files.join(path)).is_ok()
    };
    let paths = different(&base, &there)
        .into_iter()
        .filter(|path| here.get(path) != there.get(path) && !ignored(path))
        .collect();
    Ok(Work {
        project: ours,
        trees: [now, theirs],
        paths,
    })
}

/// The files with work that is not in the project.
pub fn waiting(project: &Project, run: &Path) -> Result<Vec<String>, String> {
    let place = of(run).ok_or("This chat has no worktree.")?;
    Ok(work(project, run, &place)?.paths)
}

/// Why work did not come into the project.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// The project changed on the same lines of these files. Nothing was written.
    Clash(Vec<String>),
    Problem(String),
}

/// Brings the worktree's work into the project's folder, all of it or nothing.
/// Returns how many files changed.
pub fn bring(project: &Project, run: &Path) -> Result<usize, Refused> {
    let _alone = alone();
    let mut place = of(run).ok_or(Refused::Problem("This chat has no worktree.".into()))?;
    let work = work(project, run, &place).map_err(Refused::Problem)?;
    let open: Vec<_> = place
        .mixed
        .iter()
        .filter(|path| has_marks(&place.files.join(path)))
        .cloned()
        .collect();
    if !open.is_empty() {
        return Err(Refused::Problem(format!(
            "Both versions are still in {}. Pick one first, or let the agent do it.",
            open.join(", ")
        )));
    }
    let [now, theirs] = &work.trees;
    let step = [place.base.as_str(), theirs];
    match carry(&work.project, &run.join("bring"), now, step, &work.paths) {
        Ok(()) => {}
        Err(Stop::Clash(files)) => return Err(Refused::Clash(files)),
        Err(Stop::Failed(problem)) => return Err(Refused::Problem(problem)),
    }
    place.base = theirs.clone();
    place.mixed.clear();
    place.save(run).map_err(Refused::Problem)?;
    Ok(work.paths.len())
}

fn has_marks(file: &Path) -> bool {
    let start = format!("<<<<<<< {MINE}");
    fs::read(file).is_ok_and(|text| {
        String::from_utf8_lossy(&text)
            .lines()
            .any(|line| line == start)
    })
}

/// Brings what is new in the project into the worktree. Where the two clash, the file gets
/// both versions, for the agent to pick from. Returns those files.
pub fn mix(project: &Project, run: &Path) -> Result<Vec<String>, String> {
    let _alone = alone();
    let mut place = of(run).ok_or("This chat has no worktree.")?;
    if place.kept.is_some() || !place.files.is_dir() {
        return Err("Reply in the chat first, so that its worktree is there again.".into());
    }
    let work = work(project, run, &place)?;
    let [ours, theirs] = &work.trees;
    let look = look(&project.working_in(place.files.clone()), run, "mix")?;
    let (base, here, there) = (
        read(&look, &place.base)?,
        read(&look, ours)?,
        read(&look, theirs)?,
    );
    let scratch = run.join("mix");
    let mut plain = vec![];
    let mut both = vec![];
    for path in different(&base, &here) {
        let versions = [there.get(&path), base.get(&path), here.get(&path)];
        // Ignored in one of the two places, so it is not something to mix.
        let ignored = |version: Option<_>, folder: &Path| {
            version.is_none() && fs::symlink_metadata(folder.join(&path)).is_ok()
        };
        if ignored(versions[0], &place.files) || ignored(versions[2], &project.folder) {
            continue;
        }
        if versions[0] == versions[1] || versions[0] == versions[2] {
            plain.push(path);
            continue;
        }
        match undo::merge(&look, &scratch, versions) {
            Some((0, _)) => plain.push(path),
            Some((_, text)) => both.push((path, text)),
            None => {
                return Err(format!(
                    "{path} changed in both places and cannot be mixed. Make it the same in the \
                     project and the worktree, then try again."
                ));
            }
        }
    }
    match carry(&look, &scratch, theirs, [&place.base, ours], &plain) {
        Ok(()) => {}
        Err(Stop::Failed(problem)) => return Err(problem),
        Err(Stop::Clash(files)) => return Err(format!("{} in the way.", were(&files))),
    }
    for (path, text) in &both {
        fs::write(place.files.join(path), text)
            .map_err(|e| format!("{path} could not be written: {e}"))?;
    }
    place.base = ours.clone();
    place.mixed = both.into_iter().map(|(path, _)| path).collect();
    place.save(run)?;
    Ok(place.mixed)
}

/// Removes a chat's worktree. Its files, except ignored ones, come back with the next reply.
/// A branch with commits that are nowhere else stays.
pub fn remove(project: &Project, run: &Path) -> Result<(), String> {
    let _alone = alone();
    let mut place = of(run).ok_or("This chat has no worktree.")?;
    let there = project.working_in(place.files.clone());
    if place.kept.is_none() && place.files.is_dir() {
        place.kept = Some(snapshot(&look(&there, run, "worktree")?)?);
        if let Ok(commit) = git(&place.top, &["rev-parse", "HEAD"]) {
            place.commit = commit.trim().to_owned();
        }
        place.save(run)?;
    }
    if let Err(problem) = remove_folder(project, &place.top, true) {
        // It is still there, so the chat goes on in it.
        if place.files.is_dir() {
            place.kept = None;
            place.save(run)?;
        }
        return Err(problem);
    }
    // Refuses when that would lose commits.
    let _ = git(&project.folder, &["branch", "--delete", &place.branch]);
    let _ = fs::remove_file(last_index(&there));
    Ok(())
}

fn remove_folder(project: &Project, top: &Path, force: bool) -> Result<(), String> {
    let path = top.to_string_lossy();
    let mut arguments = vec!["worktree", "remove"];
    if force {
        arguments.push("--force");
    }
    arguments.push(&path);
    git(&project.folder, &arguments).map(|_| ())
}

/// Removes a worktree that Motto did not make. Git refuses when it holds unsaved work.
pub fn remove_other(project: &Project, top: &Path) -> Result<(), String> {
    remove_folder(project, top, false)
}

/// One worktree of a project, whoever made it.
#[derive(Clone, Debug)]
pub struct Row {
    pub top: PathBuf,
    /// `None` when it is not on a branch.
    pub branch: Option<String>,
    /// The chat it belongs to, and what that chat was asked.
    pub chat: Option<(String, String)>,
    /// How many files have work that is only here. For one that Motto did not make, the files
    /// that are not committed.
    pub waiting: Result<usize, String>,
    /// Commits that no other branch has.
    pub commits: usize,
    /// The folder was deleted without telling git.
    pub missing: bool,
    /// How long ago someone worked on it.
    pub age: Option<String>,
}

/// Every worktree of the project, except the project's own folder.
pub fn list(project: &Project) -> Vec<Row> {
    let Ok(text) = git(&project.folder, &["worktree", "list", "--porcelain", "-z"]) else {
        return vec![];
    };
    let own = git(&project.folder, &["rev-parse", "--show-toplevel"]).unwrap_or_default();
    let own = Path::new(own.trim_end_matches('\n'));
    let runs = fs::read_dir(project.runs_dir()).into_iter().flatten();
    let chats: HashMap<PathBuf, (PathBuf, Worktree)> = runs
        .flatten()
        .map(|run| run.path())
        .filter_map(|run| of(&run).map(|place| (place.top.clone(), (run, place))))
        .filter(|(_, (_, place))| place.kept.is_none())
        .collect();
    // The first one is the repository itself.
    let blocks: Vec<_> = text.split("\0\0").skip(1).collect();
    let mut rows = vec![];
    for block in blocks {
        let field = |name: &str| {
            let mut lines = block.split('\0');
            lines.find_map(|line| line.strip_prefix(name))
        };
        let Some(top) = field("worktree ").map(PathBuf::from) else {
            continue;
        };
        if top == own {
            continue;
        }
        let branch = field("branch refs/heads/").map(str::to_owned);
        let missing = !top.is_dir();
        let chat = chats.get(&top);
        let waiting = match chat {
            _ if missing => Ok(0),
            Some((run, place)) => work(project, run, place).map(|work| work.paths.len()),
            None => git(&top, &["status", "--porcelain", "-z", "--no-renames"])
                .map(|list| list.split('\0').filter(|line| !line.is_empty()).count()),
        };
        rows.push(Row {
            commits: if missing {
                0
            } else {
                own_commits(&top, branch.as_deref())
            },
            chat: chat.map(|(run, _)| {
                let id = run.file_name().unwrap_or_default().to_string_lossy();
                (id.to_string(), history::title(project, &id))
            }),
            age: match chat {
                Some((run, _)) => history::last_active(run),
                None => fs::metadata(&top)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(history::age_of),
            },
            branch,
            waiting,
            missing,
            top,
        });
    }
    rows
}

fn own_commits(top: &Path, branch: Option<&str>) -> usize {
    let mut arguments = vec!["rev-list", "--count", "HEAD", "--not"];
    let exclude = branch.map(|branch| format!("--exclude={branch}"));
    arguments.extend(exclude.as_deref());
    arguments.extend(["--branches", "--remotes"]);
    let count = git(top, &arguments).unwrap_or_default();
    count.trim().parse().unwrap_or(0)
}

/// The space that comes free when the folder goes. Files that still share their space with
/// the project's take none.
pub fn size(folder: &Path) -> u64 {
    let mut total = 0;
    let mut seen = std::collections::HashSet::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(about) = entry.metadata() else {
                continue;
            };
            if about.is_dir() {
                folders.push(entry.path());
            } else if about.is_file() && (about.nlink() == 1 || seen.insert(about.ino())) {
                total += private_size(&entry.path()).unwrap_or(about.blocks() * 512);
            }
        }
    }
    total
}

fn private_size(file: &Path) -> Option<u64> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    // SAFETY: all fields are numbers, for which 0 is fine.
    let mut wanted: libc::attrlist = unsafe { std::mem::zeroed() };
    wanted.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    wanted.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    // The length of the answer in 4 bytes, then the size in 8.
    let mut answer = [0_u8; 12];
    // SAFETY: the pointers are valid for the call, and it writes at most the given length.
    let result = unsafe {
        libc::getattrlist(
            path.as_ptr(),
            (&raw mut wanted).cast(),
            answer.as_mut_ptr().cast(),
            answer.len(),
            libc::FSOPT_ATTR_CMN_EXTENDED | libc::FSOPT_NOFOLLOW,
        )
    };
    let length = u32::from_ne_bytes(answer[..4].try_into().ok()?);
    (result == 0 && length == 12).then(|| u64::from_ne_bytes(answer[4..].try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats;
    use crate::library::Library;

    const LONG: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

    struct Test {
        project: Project,
    }

    impl Test {
        /// A project in a folder below the top of its repository.
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let all = std::env::temp_dir().join(format!("motto-worktrees-{id}-{name}"));
            let _ = fs::remove_dir_all(&all);
            let folder = all.join("repo/app");
            fs::create_dir_all(&folder).unwrap();
            let library = Library::new(all.join("data/diagrams"));
            let project = Project::open_with(&folder, library).unwrap();
            let test = Self { project };
            let top = folder.parent().unwrap();
            git(top, &["init", "-q", "-b", "main"]).unwrap();
            for (key, value) in [
                ("user.name", "Test"),
                ("user.email", "test@example.com"),
                ("commit.gpgsign", "false"),
            ] {
                git(top, &["config", key, value]).unwrap();
            }
            test.write("a.txt", LONG);
            test.write("gone.txt", "x\n");
            test.write(".gitignore", "build/\n.env\n.venv/\n");
            git(top, &["add", "."]).unwrap();
            git(top, &["commit", "-qm", "Start"]).unwrap();
            test
        }

        fn write(&self, name: &str, text: &str) {
            write(&self.project.folder, name, text);
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.project.folder.join(name)).unwrap_or_default()
        }

        fn run(&self, name: &str) -> PathBuf {
            let run = self.project.runs_dir().join(name);
            fs::create_dir_all(&run).unwrap();
            run
        }
    }

    fn write(folder: &Path, name: &str, text: &str) {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn see(folder: &Path, name: &str) -> String {
        fs::read_to_string(folder.join(name)).unwrap_or_default()
    }

    #[test]
    fn names_are_short_and_safe() {
        assert_eq!(slug("Let's fix the *sidebar*!"), "let-s-fix-the-sidebar");
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("çöş"), "chat");
        let long = slug("update the usage left dropdown so it looks better");
        assert_eq!(long, "update-the-usage-left-dropdown");
    }

    #[test]
    fn a_fork_works_on_its_own_copy_of_the_same_files() {
        let test = Test::new("fork");
        let (project, one, two) = (&test.project, test.run("one"), test.run("two"));
        fork(project, &one, &two, "Fix it").unwrap();
        assert!(of(&two).is_none());

        let first = create(project, &one, "Fix it").unwrap();
        write(&first.files, "a.txt", "first");
        write(&first.files, "new.txt", "new");
        git(&first.top, &["add", "."]).unwrap();
        git(&first.top, &["commit", "-qm", "Work"]).unwrap();
        write(&first.files, "new.txt", "newer");
        fork(project, &one, &two, "Fix it").unwrap();
        let second = of(&two).unwrap();
        assert_ne!((&first.branch, &first.top), (&second.branch, &second.top));
        assert!(!second.is_removed());
        assert_eq!(see(&second.files, "a.txt"), "first");
        assert_eq!(see(&second.files, "new.txt"), "newer");
        let log = git(&second.top, &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(log.trim(), "Work");
        assert_eq!(waiting(project, &two), waiting(project, &one));

        write(&second.files, "a.txt", "second");
        assert_eq!(see(&first.files, "a.txt"), "first");
        assert_eq!(test.read("a.txt"), LONG);

        // One whose folder was removed can be forked too.
        remove(project, &one).unwrap();
        let three = test.run("three");
        fork(project, &one, &three, "Fix it").unwrap();
        assert_eq!(see(&of(&three).unwrap().files, "new.txt"), "newer");
        assert!(of(&one).unwrap().is_removed());
    }

    #[test]
    fn a_chat_with_work_of_its_own_stays_until_that_is_in_the_project() {
        let (test, other) = (Test::new("move"), Test::new("move-other"));
        let (project, run) = (&test.project, test.run("one"));
        fs::write(run.join("input.md"), "Fix it").unwrap();
        let place = create(project, &run, "Fix it").unwrap();
        write(&place.files, "a.txt", "work");
        assert!(chats::move_to(project, "one", &other.project).is_err());
        assert!(place.files.is_dir());
        assert_eq!(
            fs::read_dir(other.project.runs_dir()).map_or(0, Iterator::count),
            0
        );

        bring(project, &run).unwrap();
        let id = chats::move_to(project, "one", &other.project).unwrap();
        assert!(!place.top.exists() && !run.exists());
        let moved = other.project.runs_dir().join(id);
        assert!(moved.is_dir() && of(&moved).is_none());
        assert_eq!(test.read("a.txt"), "work");
    }

    #[test]
    fn a_deleted_chat_takes_its_worktree_along_but_not_its_commits() {
        let test = Test::new("delete");
        let (project, run) = (&test.project, test.run("one"));
        fs::write(run.join("input.md"), "Fix it").unwrap();
        let place = create(project, &run, "Fix it").unwrap();
        write(&place.files, "a.txt", "work");
        git(&place.top, &["add", "."]).unwrap();
        git(&place.top, &["commit", "-qm", "Work"]).unwrap();
        chats::delete(project, "one").unwrap();
        assert!(!place.top.exists() && !run.exists());
        let log = git(
            &project.folder,
            &["log", "-1", "--format=%s", &place.branch],
        )
        .unwrap();
        assert_eq!(log.trim(), "Work");
        assert_eq!(test.read("a.txt"), LONG);
    }

    #[test]
    fn starts_with_everything_and_brings_work_back() {
        let test = Test::new("bring");
        let project = &test.project;
        // Not committed, new, removed, and ignored.
        test.write("a.txt", &LONG.replace('1', "one"));
        test.write("src/new.txt", "new\n");
        fs::remove_file(project.folder.join("gone.txt")).unwrap();
        test.write("build/out", "built\n");
        test.write(".env", "KEY=1\n");
        test.write(".venv/bin/python", "x\n");
        let status = ["status", "--porcelain", "--untracked-files=all"];
        let before = git(&project.folder, &status).unwrap();

        let run = test.run("1");
        let place = create(project, &run, "Do it").unwrap();
        assert_eq!(place.branch, "motto/do-it");
        let home = project.folder.join(".motto/worktrees");
        assert_eq!(place.files, home.join("do-it/app"));
        let there = |name: &str| see(&place.files, name);
        assert_eq!(there("a.txt"), LONG.replace('1', "one"));
        assert_eq!(there("src/new.txt"), "new\n");
        assert!(!place.files.join("gone.txt").exists());
        assert_eq!(there("build/out") + &there(".env"), "built\nKEY=1\n");
        assert!(!place.files.join(".venv").exists());
        // The project does not notice.
        assert_eq!(git(&project.folder, &status).unwrap(), before);
        assert_eq!(waiting(project, &run).unwrap(), Vec::<String>::new());
        // Another chat with the same words.
        let second = create(project, &test.run("2"), "do it").unwrap();
        assert_eq!(second.branch, "motto/do-it-2");
        // The first copy is not in the second, and cleaning up leaves both.
        assert!(!second.files.join(".motto/worktrees").exists());
        git(&project.folder, &["clean", "-fdxq", ".motto/worktrees"]).unwrap();
        assert!(place.files.join("a.txt").exists() && second.files.join("a.txt").exists());

        // Both change, in different places.
        write(&place.files, "a.txt", &there("a.txt").replace('9', "nine"));
        write(&place.files, "made.txt", "made\n");
        write(&place.files, "build/out", "changed\n");
        test.write("a.txt", &LONG.replace('1', "ONE"));
        assert_eq!(waiting(project, &run).unwrap(), ["a.txt", "made.txt"]);
        let rows = list(project);
        let row = rows.iter().find(|r| r.top == place.top).unwrap();
        assert_eq!(
            (rows.len(), row.waiting.clone(), row.commits),
            (2, Ok(2), 0)
        );
        assert_eq!(row.chat.as_ref().unwrap().0, "1");
        assert_eq!(bring(project, &run), Ok(2));
        assert_eq!(
            test.read("a.txt"),
            LONG.replace('1', "ONE").replace('9', "nine")
        );
        assert_eq!(
            test.read("made.txt") + &test.read("build/out"),
            "made\nbuilt\n"
        );
        assert_eq!(bring(project, &run), Ok(0));
    }

    #[test]
    fn clashes_are_mixed_for_the_agent() {
        let test = Test::new("clash");
        let project = &test.project;
        let run = test.run("1");
        let place = create(project, &run, "x").unwrap();
        write(&place.files, "a.txt", &LONG.replace('5', "worktree"));
        write(&place.files, "b.txt", "b\n");
        test.write("a.txt", &LONG.replace('5', "project"));
        test.write("c.txt", "c\n");
        let refused = Err(Refused::Clash(vec!["a.txt".into()]));
        assert_eq!(bring(project, &run), refused);
        assert_eq!(test.read("b.txt"), "");

        assert_eq!(mix(project, &run).unwrap(), ["a.txt"]);
        let mixed = see(&place.files, "a.txt");
        assert!(
            mixed.contains("<<<<<<< this worktree\nworktree\n"),
            "{mixed}"
        );
        assert!(mixed.contains("project\n>>>>>>> the project"), "{mixed}");
        assert_eq!(see(&place.files, "c.txt"), "c\n");
        assert!(matches!(bring(project, &run), Err(Refused::Problem(_))));
        write(&place.files, "a.txt", &LONG.replace('5', "both"));
        assert_eq!(bring(project, &run), Ok(2));
        assert_eq!(test.read("a.txt"), LONG.replace('5', "both"));

        // Changed here, deleted there: nobody can mix that.
        fs::remove_file(place.files.join("a.txt")).unwrap();
        test.write("a.txt", "more\n");
        assert!(mix(project, &run).unwrap_err().contains("a.txt"));
        assert!(matches!(bring(project, &run), Err(Refused::Clash(_))));
        assert_eq!(test.read("a.txt"), "more\n");
    }

    #[test]
    fn ignoring_a_file_does_not_remove_it() {
        let test = Test::new("ignore");
        let project = &test.project;
        // In the repository although a rule ignores it.
        test.write("build/kept.txt", "kept\n");
        git(&project.folder, &["add", "--force", "build/kept.txt"]).unwrap();
        test.write("local.txt", "mine\n");
        // Motto has seen this one before it was ignored.
        snapshot(&look(project, &test.run("0"), "x").unwrap()).unwrap();
        test.write(".gitignore", "build/\nlocal.txt\n");
        let run = test.run("1");
        let place = create(project, &run, "x").unwrap();
        test.write("a.txt", "project\n");
        write(&place.files, "a.txt", "worktree\n");
        assert_eq!(mix(project, &run).unwrap(), ["a.txt"]);
        write(&place.files, "a.txt", "both\n");
        write(&place.files, "build/kept.txt", "changed\n");
        assert_eq!(waiting(project, &run).unwrap(), ["a.txt", "build/kept.txt"]);

        // Now the agent ignores a file that was not ignored, with a fresh look.
        test.write("env.txt", "KEY\n");
        let run = test.run("2");
        let place = create(project, &run, "y").unwrap();
        write(&place.files, ".gitignore", "build/\nlocal.txt\nenv.txt\n");
        let there = project.working_in(place.files.clone());
        fs::remove_file(last_index(&there)).unwrap();
        assert_eq!(waiting(project, &run).unwrap(), [".gitignore"]);
        assert_eq!(bring(project, &run), Ok(1));
        assert_eq!(
            test.read("env.txt") + &test.read("local.txt"),
            "KEY\nmine\n"
        );
        // Also when the worktree is gone.
        remove(project, &run).unwrap();
        assert_eq!(waiting(project, &run).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_removed_worktree_comes_back() {
        let test = Test::new("remove");
        let project = &test.project;
        let run = test.run("1");
        let place = create(project, &run, "x").unwrap();
        write(&place.files, "b.txt", "b\n");
        remove(project, &run).unwrap();
        assert!(!place.top.exists());
        assert!(git(&project.folder, &["rev-parse", "--verify", &place.branch]).is_err());
        assert_eq!(list(project).len(), 0);
        // Its work can still be brought in, and the chat can go on.
        assert_eq!(waiting(project, &run).unwrap(), ["b.txt"]);
        let again = enter(project, &run).unwrap().unwrap();
        assert_eq!(again.top, place.top);
        assert_eq!(see(&again.files, "b.txt"), "b\n");

        // A branch with its own commit stays.
        git(&again.files, &["add", "."]).unwrap();
        git(&again.files, &["commit", "-qm", "Own"]).unwrap();
        assert_eq!(list(project)[0].commits, 1);
        remove(project, &run).unwrap();
        assert!(git(&project.folder, &["rev-parse", "--verify", &place.branch]).is_ok());
        let again = enter(project, &run).unwrap().unwrap();
        assert_eq!(
            git(&again.files, &["log", "-1", "--format=%s"]).unwrap(),
            "Own\n"
        );

        // Deleted in Finder.
        fs::remove_dir_all(&again.top).unwrap();
        assert!(list(project)[0].missing);
        assert!(enter(project, &run).unwrap().unwrap().files.is_dir());

        // Someone else's, with work in it.
        let other = project.library.data().join("other");
        let path = other.to_string_lossy();
        git(
            &project.folder,
            &["worktree", "add", "-q", "--detach", &path],
        )
        .unwrap();
        write(&other, "mine.txt", "mine\n");
        let rows = list(project);
        let row = rows.iter().find(|r| r.chat.is_none()).unwrap();
        assert_eq!((row.waiting.clone(), row.branch.clone()), (Ok(1), None));
        assert!(remove_other(project, &row.top).is_err());
        assert!(other.join("mine.txt").exists());
        fs::remove_file(other.join("mine.txt")).unwrap();
        remove_other(project, &row.top).unwrap();
        assert!(!other.exists());
    }

    #[test]
    fn shared_files_take_no_space() {
        let test = Test::new("size");
        let folder = &test.project.folder;
        write(folder, "one/data", &"x".repeat(400_000));
        // The disk gives a file its space when it is written out.
        let file = fs::File::open(folder.join("one/data")).unwrap();
        file.sync_all().unwrap();
        assert!(size(&folder.join("one")) >= 400_000);
        assert!(clone(&folder.join("one"), &folder.join("two")));
        assert!(size(&folder.join("two")) < 100_000);
    }
}
