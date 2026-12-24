//! Puts files back as they were before a turn, or takes that back.
//!
//! What was changed after the turn is kept where the two do not touch the same lines.
//! Otherwise nothing is written at all.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use crate::changes::{Git, Record};
use crate::project::Project;

/// The files of a turn that are undone now. `None` when the turn cannot be undone,
/// because it is from before Motto kept what that takes.
pub fn undone(patch: &Path) -> Option<BTreeSet<String>> {
    Record::read(patch).map(|record| record.undone)
}

/// Every file that is undone in a saved chat, by the chat's folder.
pub(crate) fn undone_in(run: &Path) -> Vec<String> {
    let files = fs::read_dir(run).into_iter().flatten().flatten();
    let undone: BTreeSet<String> = files
        .map(|file| file.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("changes-") && name.ends_with(".json")
        })
        .filter_map(|path| undone(&path))
        .flatten()
        .collect();
    undone.into_iter().collect()
}

/// A file as git keeps it: its mode and the name of its content.
type Kept = (String, String);

fn files(git: &Git, tree: &str) -> io::Result<HashMap<String, Kept>> {
    let list = git.text(&["ls-tree", "-r", "-z", "--full-tree", tree])?;
    Ok(list
        .split('\0')
        .filter_map(|line| {
            let (about, path) = line.split_once('\t')?;
            let mut about = about.split(' ');
            let (mode, _, name) = (about.next()?, about.next()?, about.next()?);
            Some((path.to_owned(), (mode.to_owned(), name.to_owned())))
        })
        .collect())
}

enum Step {
    Remove,
    Restore,
    /// The file changed since, so only the turn's part of it changes.
    Write(Vec<u8>),
}

/// Undoes what a turn did to these files, or does it again with `redo`.
/// Either all of them change or none.
pub fn undo(project: &Project, patch: &Path, paths: &[String], redo: bool) -> Result<(), String> {
    let mut record =
        Record::read(patch).ok_or("This chat is from before Motto could undo changes.")?;
    let (from, to) = match redo {
        true => (&record.before, &record.after),
        false => (&record.after, &record.before),
    };
    let failed = |e: io::Error| format!("Nothing was changed. The files could not be read: {e}");
    let git = Git::open(project, patch.with_extension("undo")).map_err(failed)?;
    let now = files(&git, &git.snapshot().map_err(failed)?).map_err(failed)?;
    let before = files(&git, from).map_err(failed)?;
    let after = files(&git, to).map_err(failed)?;

    let mut steps = vec![];
    let mut changed_since = vec![];
    for path in paths {
        let (now, from, to) = (now.get(path), before.get(path), after.get(path));
        let there = fs::symlink_metadata(git.folder.join(path)).is_ok();
        let known = now.is_some() == there && !through_link(&git.folder, path);
        let nested = [now, from, to].iter().flatten().any(|f| f.0 == "160000");
        let step = if !known || nested {
            None
        } else if now == to {
            continue;
        } else if now == from {
            Some(match to {
                Some(_) => Step::Restore,
                None => Step::Remove,
            })
        } else {
            merge(&git, patch, [now, from, to]).map(Step::Write)
        };
        match step {
            Some(step) => steps.push((path, step)),
            None => changed_since.push(path.as_str()),
        }
    }
    if !changed_since.is_empty() {
        let (first, more) = (changed_since[0], changed_since.len() - 1);
        let which = match more {
            0 => format!("{first} was"),
            1 => format!("{first} and 1 more file were"),
            _ => format!("{first} and {more} more files were"),
        };
        return Err(format!(
            "Nothing was changed, because {which} changed again since then."
        ));
    }

    let failed = |e: io::Error| format!("Not every file could be written: {e}");
    // A file can stand where a folder has to go, so removing comes first.
    for (path, _) in steps.iter().filter(|(_, s)| matches!(s, Step::Remove)) {
        let file = git.folder.join(path);
        fs::remove_file(&file).map_err(failed)?;
        let folders = file.ancestors().skip(1);
        for folder in folders.take_while(|folder| *folder != git.folder) {
            // Only works for a folder that is empty now.
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
    let restored: Vec<&str> = steps
        .iter()
        .filter(|(_, step)| matches!(step, Step::Restore))
        .map(|(path, _)| path.as_str())
        .collect();
    if !restored.is_empty() {
        git.run(&["read-tree", to]).map_err(failed)?;
        for some in restored.chunks(200) {
            git.run(&[&["checkout-index", "--force", "--"], some].concat())
                .map_err(failed)?;
        }
    }
    for (path, step) in &steps {
        if let Step::Write(bytes) = step {
            fs::write(git.folder.join(path), bytes).map_err(failed)?;
        }
    }
    for path in paths {
        if redo {
            record.undone.remove(path);
        } else {
            record.undone.insert(path.clone());
        }
    }
    record.save(patch).map_err(failed)
}

/// Whether a folder on the way to the file is a link, which could lead out of the project.
fn through_link(folder: &Path, path: &str) -> bool {
    let folders = Path::new(path).ancestors().skip(1);
    folders
        .filter(|f| !f.as_os_str().is_empty())
        .any(|f| fs::symlink_metadata(folder.join(f)).is_ok_and(|m| m.is_symlink()))
}

/// The file as it is now, with the step from `from` to `to` in it. `None` when they clash.
fn merge(git: &Git, patch: &Path, versions: [Option<&Kept>; 3]) -> Option<Vec<u8>> {
    let mut names = vec![];
    for (at, version) in versions.into_iter().enumerate() {
        let (mode, content) = version?;
        if !mode.starts_with("100") {
            return None;
        }
        let file = patch.with_extension(format!("merge-{at}"));
        let bytes = git.run(&["cat-file", "blob", content]).ok()?;
        fs::write(&file, bytes).ok()?;
        names.push(file);
    }
    let paths: Vec<_> = names.iter().map(|n| n.to_string_lossy()).collect();
    let merged = git.run(&["merge-file", "-p", "-q", &paths[0], &paths[1], &paths[2]]);
    for name in &names {
        let _ = fs::remove_file(name);
    }
    merged.ok()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::changes::Watch;
    use crate::project::tests::temporary;

    const LONG: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

    #[test]
    fn puts_files_back_and_forth() {
        let project = temporary("undo");
        fs::create_dir_all(project.runs_dir()).unwrap();
        let at = |name: &str| project.folder.join(name);
        let read = |name: &str| fs::read(at(name)).ok();
        fs::write(at(".gitattributes"), "* text=auto\n").unwrap();
        fs::write(at("edit.txt"), LONG).unwrap();
        fs::write(at("windows.txt"), "a\r\nb\r\n").unwrap();
        fs::write(at("image.bin"), [0, 159, 146, 150]).unwrap();
        fs::write(at("gone.sh"), "run\n").unwrap();
        fs::set_permissions(at("gone.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        let patch = project.runs_dir().join("changes-1.diff");
        assert_eq!(undone(&patch), None);

        let watch = Watch::start(&project, patch.clone()).unwrap();
        fs::write(at("edit.txt"), LONG.replace('2', "two")).unwrap();
        fs::write(at("windows.txt"), "a\r\nc\r\n").unwrap();
        fs::write(at("image.bin"), [0, 1, 2]).unwrap();
        fs::remove_file(at("gone.sh")).unwrap();
        fs::create_dir_all(at("new/deep")).unwrap();
        fs::write(at("new/deep/file [1].txt"), "new\n").unwrap();
        let files = watch.changes().unwrap();
        let all: Vec<String> = files.into_iter().map(|f| f.path).collect();
        assert_eq!(all.len(), 5);
        drop(watch);

        undo(&project, &patch, &all, false).unwrap();
        assert_eq!(read("edit.txt").unwrap(), LONG.as_bytes());
        assert_eq!(read("windows.txt").unwrap(), b"a\r\nb\r\n");
        assert_eq!(read("image.bin").unwrap(), [0, 159, 146, 150]);
        let mode = fs::metadata(at("gone.sh")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!at("new").exists());
        assert_eq!(undone(&patch).unwrap().len(), 5);

        undo(&project, &patch, &all, true).unwrap();
        assert_eq!(
            read("edit.txt").unwrap(),
            LONG.replace('2', "two").as_bytes()
        );
        assert_eq!(read("image.bin").unwrap(), [0, 1, 2]);
        assert!(!at("gone.sh").exists());
        assert_eq!(read("new/deep/file [1].txt").unwrap(), b"new\n");
        assert_eq!(undone(&patch).unwrap().len(), 0);

        // One file alone.
        undo(&project, &patch, &["image.bin".into()], false).unwrap();
        assert_eq!(read("image.bin").unwrap(), [0, 159, 146, 150]);
        assert!(!at("gone.sh").exists());
        let left: Vec<_> = fs::read_dir(project.runs_dir())
            .unwrap()
            .flatten()
            .collect();
        // Our repository, the lines and the record.
        assert_eq!(left.len(), 3);
    }

    #[test]
    fn keeps_what_changed_since() {
        let project = temporary("undo-since");
        fs::create_dir_all(project.runs_dir()).unwrap();
        let at = |name: &str| project.folder.join(name);
        fs::write(at("a.txt"), LONG).unwrap();
        fs::write(at("b.txt"), "b\n").unwrap();
        let patch = project.runs_dir().join("changes-1.diff");
        let watch = Watch::start(&project, patch.clone()).unwrap();
        fs::write(at("a.txt"), LONG.replace('2', "two")).unwrap();
        fs::write(at("b.txt"), "changed\n").unwrap();
        fs::write(at("c.txt"), "new\n").unwrap();
        watch.changes().unwrap();
        drop(watch);
        let all = ["a.txt", "b.txt", "c.txt"].map(String::from);

        // Another line of the same file.
        fs::write(at("a.txt"), LONG.replace('2', "two").replace('8', "eight")).unwrap();
        // A new file that someone went on with is not thrown away, and neither is the rest.
        fs::write(at("c.txt"), "new\nmine\n").unwrap();
        let problem = undo(&project, &patch, &all, false).unwrap_err();
        assert!(problem.contains("c.txt was changed"), "{problem}");
        assert_eq!(fs::read_to_string(at("b.txt")).unwrap(), "changed\n");

        undo(&project, &patch, &all[..2], false).unwrap();
        let a = fs::read_to_string(at("a.txt")).unwrap();
        assert_eq!(a, LONG.replace('8', "eight"));
        undo(&project, &patch, &all[..1], true).unwrap();
        let a = fs::read_to_string(at("a.txt")).unwrap();
        assert_eq!(a, LONG.replace('2', "two").replace('8', "eight"));

        // The same line.
        fs::write(at("a.txt"), LONG.replace('2', "zwei")).unwrap();
        assert!(undo(&project, &patch, &all[..1], false).is_err());
        assert!(fs::read_to_string(at("a.txt")).unwrap().contains("zwei"));
        // A folder that leads out of the project.
        assert!(!through_link(&project.folder, "x/y.txt"));
        std::os::unix::fs::symlink("/tmp", at("x")).unwrap();
        assert!(through_link(&project.folder, "x/y.txt"));
    }
}
