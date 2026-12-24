//! Runs a flow without the app: `motto-run <folder> <flow> <request> [run]`.
//!
//! With the name of a saved run, the request is a reply that goes on with it.
//! With `MOTTO_WORKTREE=1` set, a new run gets its own worktree.

use motto_core::agents::{CliRunner, Progress};
use motto_core::engine::{self, Control, Event, Job};
use motto_core::flow::Flow;
use motto_core::project::Project;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (folder, name, input, continues) = match args.as_slice() {
        [folder, name, input] => (folder, name, input, None),
        [folder, name, input, run] => (folder, name, input, Some(run.clone())),
        _ => return Err("usage: motto-run <folder> <flow> <request> [run]".into()),
    };
    let project = Project::open(folder.as_ref()).map_err(|e| e.to_string())?;
    let source = std::fs::read_to_string(project.flow_path(name)).map_err(|e| e.to_string())?;
    let job = Job {
        flow: Flow::parse(&source)?,
        flow_id: name.clone(),
        project,
        input: input.clone(),
        continues,
        worktree: std::env::var_os("MOTTO_WORKTREE").is_some(),
    };
    let control = Control::default();
    engine::run(&job, &CliRunner, &control, &|event| match event {
        Event::TaskProgress {
            task,
            progress: Progress::Action { did, detail },
        } => {
            println!("  [{}] {did:?} {detail}", task + 1)
        }
        Event::TaskProgress { .. } => {}
        Event::ApprovalNeeded { message, .. } => {
            println!("{message} [y/N]");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            control.answer(line.trim().eq_ignore_ascii_case("y"));
        }
        other => println!("{other:?}"),
    });
    Ok(())
}
