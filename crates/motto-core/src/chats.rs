//! What can be done with a whole saved chat: make a second one from it, give it to another
//! project, throw it away, or copy its text.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::engine::{self, new_run_folder, run_folder};
use crate::history;
use crate::project::Project;
use crate::trash;
use crate::worktrees;

fn folder_of(project: &Project, id: &str) -> Result<PathBuf, String> {
    history::folder_of(project, id).ok_or_else(|| "The chat is not there any more.".into())
}

/// The folder a chat works in: its own worktree while there is one, else the project.
pub fn place(project: &Project, id: &str) -> PathBuf {
    history::folder_of(project, id)
        .and_then(|run| worktrees::of(&run))
        .map(|worktree| worktree.files)
        .filter(|files| files.is_dir())
        .unwrap_or_else(|| project.folder.clone())
}

/// Copies what was said and done into the folder `to`. `skip` names the files that stay behind.
///
/// The agents' own conversations belong to the first chat and to the folder it worked in, so the
/// copy forgets them. Its agents read what was said instead.
fn copy(from: &Path, to: &Path, skip: impl Fn(&str) -> bool) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // What is left of a look at the files, or on its way to somewhere else.
        let passing = name.ends_with(".index") || !entry.file_type()?.is_file();
        if passing || name == "worktree.json" || skip(&name) {
            continue;
        }
        let new = to.join(&name);
        match name.as_str() {
            "events.jsonl" => {
                let log = fs::read(entry.path())?;
                fs::write(new, moved_log(&String::from_utf8_lossy(&log), from, to))?;
            }
            _ => {
                fs::copy(entry.path(), new)?;
            }
        }
    }
    Ok(())
}

/// The log of a chat for its new folder, without the agents' own conversations.
fn moved_log(log: &str, from: &Path, to: &Path) -> String {
    let inside = |folder: &Path| {
        let text = Value::from(folder.to_string_lossy()).to_string();
        format!("{}/", text.trim_matches('"'))
    };
    let log = log.replace(&inside(from), &inside(to));
    let mut new = String::with_capacity(log.len());
    for line in log.lines() {
        let without = line
            .contains("\"session\"")
            .then(|| serde_json::from_str::<Value>(line).ok())
            .flatten()
            .filter(|event| event["event"] == "task_finished")
            .and_then(|mut event| {
                event.as_object_mut()?.remove("session")?;
                Some(event.to_string())
            });
        new += without.as_deref().unwrap_or(line);
        new.push('\n');
    }
    new
}

/// Writes down what an old chat has only in the journal, which the copy is not in.
fn complete(project: &Project, id: &str, to: &Path, new: bool) -> io::Result<()> {
    if !to.join("input.md").is_file() {
        fs::write(to.join("input.md"), history::first_request(project, id))?;
    }
    let path = to.join("run.json");
    let mut info: Map<String, Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    info.entry("flow_name")
        .or_insert_with(|| history::flow_name(project, id).into());
    if new {
        // It begins now, which its folder's name says.
        info.remove("started");
        info.remove("continued");
    }
    fs::write(path, Value::Object(info).to_string())
}

/// Makes a second chat that starts where this one is. Returns its id.
///
/// A chat in a worktree gives the new one a worktree of its own, with the same files.
pub fn fork(project: &Project, id: &str) -> Result<String, String> {
    let failed = |e: io::Error| format!("The chat could not be copied: {e}");
    let from = folder_of(project, id)?;
    let title = history::title(project, id);
    let to = new_run_folder(project).map_err(failed)?;
    let made = copy(&from, &to, history::is_mark)
        .and_then(|()| complete(project, id, &to, true))
        .and_then(|()| {
            let title = title.strip_prefix("Fork of ").unwrap_or(&title);
            fs::write(to.join("name.txt"), format!("Fork of {title}"))
        })
        .map_err(failed)
        .and_then(|()| worktrees::fork(project, &from, &to, &title));
    if let Err(problem) = made {
        // Made a moment ago, from files that are all still there.
        let _ = fs::remove_dir_all(&to);
        return Err(problem);
    }
    Ok(name_of(&to))
}

fn name_of(run: &Path) -> String {
    let name = run.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Gives a chat to another project. Returns its id there.
///
/// Its next message works on that project's files. What it did to the files of this one stays
/// done, and cannot be undone from the chat any more.
pub fn move_to(project: &Project, id: &str, other: &Project) -> Result<String, String> {
    let failed = |e: io::Error| format!("The chat could not be moved: {e}");
    let from = folder_of(project, id)?;
    if project.folder == other.folder {
        return Err("The chat is in this project already.".into());
    }
    let worktree = worktrees::of(&from);
    if worktree.is_some() && !worktrees::waiting(project, &from)?.is_empty() {
        return Err(
            "This chat's worktree has work that is not in the project yet. Bring it into the \
             project first."
                .into(),
        );
    }
    let to = run_folder(other, id.get(..17).unwrap_or(id)).map_err(failed)?;
    // The files of a turn are kept by the project it changed, so undoing stays there.
    let undo = |name: &str| name.starts_with("changes-") && name.ends_with(".json");
    let copied = copy(&from, &to, undo)
        .and_then(|()| complete(project, id, &to, false))
        .map_err(failed)
        .and_then(|()| match &worktree {
            Some(place) if !place.is_removed() => worktrees::remove(project, &from),
            _ => Ok(()),
        });
    if let Err(problem) = copied {
        let _ = fs::remove_dir_all(&to);
        return Err(problem);
    }
    let new = name_of(&to);
    fs::remove_dir_all(&from)
        .map_err(|e| format!("The chat is in {} now, but also here: {e}", other.name()))?;
    engine::move_journal(project, id, Some((other, &new)));
    Ok(new)
}

/// Puts a chat into the Trash, and removes its worktree. Whoever asks should first tell the
/// person about work that is only there. See [`worktrees::waiting`].
pub fn delete(project: &Project, id: &str) -> Result<(), String> {
    let run = folder_of(project, id)?;
    if worktrees::of(&run).is_some_and(|place| !place.is_removed()) {
        worktrees::remove(project, &run)?;
    }
    trash::put(&run).map_err(|e| format!("The chat could not go to the Trash: {e}"))?;
    engine::move_journal(project, id, None);
    Ok(())
}

/// What was said in a chat, as Markdown.
pub fn text(project: &Project, id: &str) -> Option<String> {
    let turns = history::thread(project, id)?.turns;
    let parts = turns.into_iter().flat_map(|turn| {
        let answer = match turn.result {
            Some((true, answer)) => answer,
            Some((false, problem)) => format!("*{}*", problem.trim()),
            None => String::new(),
        };
        [("You", turn.request), ("Answer", answer)]
    });
    let parts = parts.filter(|(_, text)| !text.trim().is_empty());
    let parts: Vec<_> = parts
        .map(|(who, text)| format!("## {who}\n\n{}\n", text.trim()))
        .collect();
    let title = history::title(project, id);
    Some(format!("# {title}\n\n{}", parts.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::temporary;

    const ID: &str = "2026-01-01-100000";

    /// A chat with one answered message, a picture, a change, and an agent's conversation.
    fn chat(name: &str) -> (Project, PathBuf) {
        let project = temporary(name);
        let run = project.runs_dir().join(ID);
        fs::create_dir_all(&run).unwrap();
        let inside = |name: &str| run.join(name).display().to_string();
        let log = format!(
            r#"{{"event":"task_started","task":0,"step":"a","agent":"claude","title":"t"}}
{{"event":"task_finished","task":0,"ok":true,"output":"Blue","files":["{}"],"seconds":1,"session":"s1"}}
{{"event":"changed","files":[{{"path":"a.txt","added":1,"removed":0}}],"patch":"{}"}}
{{"event":"finished","ok":true,"message":"Blue"}}
"#,
            inside("01-1.png"),
            inside("changes-1.diff"),
        );
        for (name, text) in [
            ("events.jsonl", log.as_str()),
            ("input.md", "Which color?"),
            (
                "run.json",
                r#"{"flow_id":"router","flow_name":"Router","continued":"2026-01-05-100000"}"#,
            ),
            ("01-1.png", "picture"),
            ("changes-1.diff", "diff"),
            ("changes-1.json", "{}"),
            ("pinned", ""),
            ("project-3.index", "left over"),
        ] {
            fs::write(run.join(name), text).unwrap();
        }
        let line = |id: &str| format!("- {id} · Router · finished · Which color?\n");
        fs::write(
            project.journal_path(),
            line(ID) + &line("2026-01-02-100000"),
        )
        .unwrap();
        (project, run)
    }

    #[test]
    fn a_fork_has_the_same_past_and_its_own_future() {
        let (project, run) = chat("chats-fork");
        let id = fork(&project, ID).unwrap();
        let new = project.runs_dir().join(&id);
        let old = history::thread(&project, ID).unwrap();
        let thread = history::thread(&project, &id).unwrap();
        assert_eq!(thread.turns, old.turns);
        assert_eq!(thread.tasks, old.tasks);
        assert_eq!((old.sessions.len(), thread.sessions.len()), (1, 0));
        assert!(new.join("changes-1.json").exists());
        assert!(!new.join("project-3.index").exists());
        assert!(!new.join("pinned").exists());
        assert_eq!(history::title(&project, &id), "Fork of Which color?");

        // It needs nothing from the first one.
        let log = fs::read_to_string(new.join("events.jsonl")).unwrap();
        assert!(!log.contains(run.to_str().unwrap()));
        assert!(log.contains(new.join("01-1.png").to_str().unwrap()));
        // The new one is the latest, although the first one is pinned.
        let rows = history::list(&project, 10).rows;
        assert_eq!((&rows[0].id[..], &rows[1].id[..]), (ID, &id[..]));
        assert_eq!(rows[1].active, id);

        let again = fork(&project, &id).unwrap();
        assert_eq!(history::title(&project, &again), "Fork of Which color?");
        assert!(fork(&project, "not-there").is_err());
        assert!(fork(&project, "../runs").is_err());
    }

    #[test]
    fn a_moved_chat_is_only_in_the_other_project() {
        let (project, run) = chat("chats-move");
        let other = temporary("chats-move-other");
        fs::create_dir_all(other.runs_dir().join(ID)).unwrap();
        let id = move_to(&project, ID, &other).unwrap();
        // Another chat had its name already.
        assert_eq!(id, format!("{ID}-2"));
        assert!(!run.exists());
        assert_eq!(history::list(&project, 10).total, 0);
        let row = &history::list(&other, 10).rows[0];
        assert_eq!((&row.request[..], row.pinned), ("Which color?", true));
        assert_eq!(row.active, "2026-01-05-100000");
        let new = other.runs_dir().join(&id);
        assert!(new.join("changes-1.diff").exists());
        assert!(!new.join("changes-1.json").exists());
        assert!(history::thread(&other, &id).unwrap().sessions.is_empty());

        let journal = |project: &Project| fs::read_to_string(project.journal_path()).unwrap();
        assert!(!journal(&project).contains(ID));
        assert!(journal(&project).contains("2026-01-02-100000"));
        assert!(journal(&other).contains(&format!("- {id} · Router · finished")));
        assert!(move_to(&other, &id, &other).is_err());
        assert!(new.exists());
    }

    #[test]
    fn a_deleted_chat_is_gone() {
        let (project, run) = chat("chats-delete");
        delete(&project, ID).unwrap();
        assert!(!run.exists());
        let journal = fs::read_to_string(project.journal_path()).unwrap();
        assert!(!journal.contains(ID));
        assert!(delete(&project, ID).is_err());
        assert!(delete(&project, "").is_err());
        assert!(delete(&project, "..").is_err());
        assert!(project.runs_dir().exists());
    }

    #[test]
    fn a_chat_reads_as_text() {
        let (project, _) = chat("chats-text");
        assert_eq!(
            text(&project, ID).unwrap(),
            "# Which color?\n\n## You\n\nWhich color?\n\n## Answer\n\nBlue\n"
        );
        assert_eq!(text(&project, "not-there"), None);
    }
}
