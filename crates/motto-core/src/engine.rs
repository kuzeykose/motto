//! Walks a flow: runs each step, then decides what is next.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::agents::{Access, AgentKind, Progress, Reply, Request, Runner};
use crate::changes::{Change, Watch};
use crate::direct;
use crate::expr;
use crate::flow::{AgentStep, END, EdgeKind, Flow, ManagerStep, Step};
use crate::history::{self, Session, Thread, Turn};
use crate::project::Project;
use crate::{undo, worktrees};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The person replied to a run that had ended.
    Asked {
        text: String,
        flow_id: String,
        flow_name: String,
    },
    StepStarted {
        step: String,
    },
    StepFinished {
        step: String,
        ok: bool,
    },
    /// The run moved along an edge, and why.
    Moved {
        from: String,
        to: String,
        #[serde(serialize_with = "edge_code")]
        kind: EdgeKind,
        why: String,
    },
    /// An agent got a task. A manager step starts many.
    TaskStarted {
        task: usize,
        step: String,
        agent: AgentKind,
        /// `None` when it was left to the agent's own settings.
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        title: String,
    },
    TaskProgress {
        task: usize,
        #[serde(flatten)]
        progress: Progress,
    },
    TaskFinished {
        task: usize,
        ok: bool,
        output: String,
        files: Vec<PathBuf>,
        /// How long the agent worked.
        seconds: u64,
        /// The agent's own conversation, if a later reply can go on with it.
        session: Option<String>,
    },
    /// The chat has its own worktree, and work starts in it.
    Placed {
        branch: String,
    },
    /// What this turn changed in the folder so far. The lines themselves are in `patch`.
    Changed {
        files: Vec<Change>,
        patch: PathBuf,
    },
    ApprovalNeeded {
        step: String,
        message: String,
    },
    Finished {
        ok: bool,
        message: String,
    },
}

fn edge_code<S: serde::Serializer>(kind: &EdgeKind, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&kind.code())
}

/// The most letters of a command or path that are kept.
const DETAIL: usize = 160;

/// The message of a run, step or task that the person stopped.
pub const STOPPED: &str = "Stopped.";

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Finished,
    Failed,
    Stopped,
}

impl End {
    pub fn of(ok: bool, message: &str) -> Self {
        match (ok, message) {
            (true, _) => Self::Finished,
            (false, STOPPED) => Self::Stopped,
            (false, _) => Self::Failed,
        }
    }
}

/// Lets the UI stop a run, or answer an approval.
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    answer: Mutex<Option<bool>>,
    answered: Condvar,
    /// The run folder, once the run has made it.
    folder: OnceLock<PathBuf>,
}

impl Control {
    pub fn folder(&self) -> Option<&Path> {
        self.folder.get().map(PathBuf::as_path)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn answer(&self, yes: bool) {
        *self.answer.lock().unwrap() = Some(yes);
        self.answered.notify_all();
    }

    fn wait_for_answer(&self) -> Result<bool, String> {
        let mut answer = self.answer.lock().unwrap();
        loop {
            if self.is_cancelled() {
                return Err(STOPPED.into());
            }
            if let Some(yes) = answer.take() {
                return Ok(yes);
            }
            answer = self
                .answered
                .wait_timeout(answer, Duration::from_millis(100))
                .unwrap()
                .0;
        }
    }
}

type Sink<'a> = &'a (dyn Fn(Event) + Sync);

/// What to run.
#[derive(Clone, Debug)]
pub struct Job {
    pub flow: Flow,
    /// The flow's file name.
    pub flow_id: String,
    pub project: Project,
    pub input: String,
    /// The saved run this replies to. Its agents go on with their own conversations.
    pub continues: Option<String>,
    /// Whether a new run gets its own worktree. A reply goes on where the run was.
    pub worktree: bool,
}

/// Runs a flow to its end. Blocks, so call it from its own thread.
pub fn run(job: &Job, runner: &dyn Runner, control: &Control, sink: Sink) {
    let Job {
        flow,
        flow_id,
        project,
        input,
        continues,
        worktree,
    } = job;
    let opened = match continues {
        Some(id) => open_run_folder(project, id),
        None => new_run_folder(project).map(|folder| (folder, Thread::default())),
    };
    let (folder, thread) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            let message = format!("Could not open the run folder: {e}");
            return sink(Event::Finished { ok: false, message });
        }
    };
    let _ = control.folder.set(folder.clone());
    if continues.is_none() {
        let started = chrono::Local::now().to_rfc3339();
        let info = json!({"flow_id": flow_id, "flow_name": flow.name, "started": started});
        let _ = fs::write(folder.join("run.json"), info.to_string());
        let _ = fs::write(folder.join("input.md"), input);
    }
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("events.jsonl"));
    let log = Mutex::new(log.ok());
    let sink = |event: Event| {
        // The whole message is saved when it is there. Its pieces are only for the screen.
        let piece = matches!(
            event,
            Event::TaskProgress {
                progress: Progress::Partial(_),
                ..
            }
        );
        if !piece
            && let Some(log) = log.lock().unwrap().as_mut()
            && let Ok(line) = serde_json::to_string(&event)
        {
            let _ = writeln!(log, "{line}");
        }
        sink(event)
    };
    if let Some(id) = continues {
        // Whoever goes on with a chat wants it back in the list.
        let _ = history::archive(project, id, false);
        // The last line may be cut off if the app quit while it was written.
        if let Some(log) = log.lock().unwrap().as_mut() {
            let _ = writeln!(log);
        }
        sink(Event::Asked {
            text: input.clone(),
            flow_id: flow_id.clone(),
            flow_name: flow.name.clone(),
        });
    }
    let place = match continues {
        None if *worktree => worktrees::create(project, &folder, input).map(Some),
        _ => worktrees::enter(project, &folder),
    };
    let place = match place {
        Ok(place) => place,
        Err(message) => return sink(Event::Finished { ok: false, message }),
    };
    let own;
    let project = match place {
        Some(place) => {
            sink(Event::Placed {
                branch: place.branch,
            });
            own = project.working_in(place.files);
            &own
        }
        None => project,
    };
    let patch = folder.join(format!("changes-{}.diff", thread.turns.len() + 1));
    let watch = flow
        .writes()
        .then(|| Watch::start(project, patch))
        .flatten();
    // Whoever has to answer a question, or reads the result, sees what changed first.
    let sink = |event: Event| {
        if matches!(event, Event::ApprovalNeeded { .. } | Event::Finished { .. })
            && let Some(watch) = &watch
            && let Ok(files) = watch.changes()
        {
            let patch = watch.patch.clone();
            sink(Event::Changed { files, patch });
        }
        sink(event)
    };
    let mut run = Run {
        flow,
        flow_id,
        project,
        runner,
        control,
        sink: &sink,
        folder: &folder,
        scope: Map::from_iter([("input".to_owned(), input.as_str().into())]),
        tasks: AtomicCounter(thread.tasks.into()),
        turns: thread.turns,
        sessions: Mutex::new(
            thread
                .sessions
                .into_iter()
                .filter(|((flow, ..), _)| *flow == direct::family(flow_id))
                .map(|((_, step, agent), session)| ((step, agent), session))
                .collect(),
        ),
        answer: String::new(),
    };
    let result = run.walk();
    let (ok, message) = match result {
        Ok(()) => (true, run.answer.clone()),
        Err(_) if control.is_cancelled() => (false, STOPPED.to_owned()),
        Err(e) => (false, e),
    };
    let _ = journal(project, flow, input, &folder, End::of(ok, &message));
    sink(Event::Finished { ok, message });
}

/// Opens a saved run to go on with it, and notes when.
fn open_run_folder(project: &Project, id: &str) -> std::io::Result<(PathBuf, Thread)> {
    let thread = history::thread(project, id)
        .ok_or_else(|| std::io::Error::other("the run is not there any more"))?;
    let folder = project.runs_dir().join(id);
    let path = folder.join("run.json");
    let mut info: Map<String, Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    info.insert("continued".into(), stamp().into());
    let _ = fs::write(path, Value::Object(info).to_string());
    Ok((folder, thread))
}

fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d-%H%M%S").to_string()
}

pub(crate) fn new_run_folder(project: &Project) -> std::io::Result<PathBuf> {
    run_folder(project, &stamp())
}

/// Makes a folder with this name, or with a number after it when there is one already.
pub(crate) fn run_folder(project: &Project, stamp: &str) -> std::io::Result<PathBuf> {
    fs::create_dir_all(project.runs_dir())?;
    for n in 1.. {
        let name = if n == 1 {
            stamp.to_owned()
        } else {
            format!("{stamp}-{n}")
        };
        match fs::create_dir(project.runs_dir().join(&name)) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            result => return result.map(|_| project.runs_dir().join(name)),
        }
    }
    unreachable!()
}

/// Chats end at any time, so only one at a time changes a journal.
static JOURNAL: Mutex<()> = Mutex::new(());

fn journal(
    project: &Project,
    flow: &Flow,
    input: &str,
    folder: &Path,
    end: End,
) -> std::io::Result<()> {
    let _alone = JOURNAL.lock();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(project.journal_path())?;
    let run = folder.file_name().unwrap_or_default().to_string_lossy();
    let result = match end {
        End::Finished => "finished",
        End::Failed => "did not finish",
        End::Stopped => "stopped",
    };
    writeln!(
        file,
        "- {run} · {} · {result} · {}",
        flow.name,
        title(input)
    )
}

/// Takes a run's lines out of the journal, and gives them to another project under a new name.
/// The journal is only a list, so a problem with it stops nothing.
pub(crate) fn move_journal(project: &Project, id: &str, to: Option<(&Project, &str)>) {
    let _alone = JOURNAL.lock();
    let path = project.journal_path();
    let Ok(all) = fs::read_to_string(&path) else {
        return;
    };
    let start = format!("- {id} · ");
    let (gone, kept): (Vec<_>, Vec<_>) = all
        .split_inclusive('\n')
        .partition(|line| line.starts_with(&start));
    if gone.is_empty() {
        return;
    }
    let new = path.with_extension("new");
    if fs::write(&new, kept.concat()).is_err() || fs::rename(&new, &path).is_err() {
        return;
    }
    let Some((other, name)) = to else { return };
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(other.journal_path());
    if let Ok(mut file) = file {
        let lines = gone.iter().map(|line| &line[start.len()..]);
        let lines: Vec<_> = lines.map(|rest| format!("- {name} · {rest}")).collect();
        let _ = file.write_all(lines.concat().as_bytes());
    }
}

/// The first line, short enough for a list.
pub fn title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    if line.chars().count() > 90 {
        line.chars().take(90).chain(['…']).collect()
    } else {
        line.to_owned()
    }
}

/// `text`, cut at `limit` characters.
fn shorten(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}… (cut short)", &text[..end]),
        None => text.to_owned(),
    }
}

struct AtomicCounter(std::sync::atomic::AtomicUsize);

impl AtomicCounter {
    fn next(&self) -> usize {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

struct Run<'a> {
    flow: &'a Flow,
    flow_id: &'a str,
    project: &'a Project,
    runner: &'a dyn Runner,
    control: &'a Control,
    sink: Sink<'a>,
    folder: &'a Path,
    /// What conditions and templates can see: `input`, and one entry per step.
    scope: Map<String, Value>,
    tasks: AtomicCounter,
    /// The turns before this one.
    turns: Vec<Turn>,
    /// Each agent's own conversation, by step.
    sessions: Mutex<HashMap<(String, AgentKind), Session>>,
    /// The latest answer, which becomes the result of the run.
    answer: String,
}

struct Move {
    to: String,
    kind: EdgeKind,
    why: String,
}

impl Move {
    fn new(to: &Option<String>, kind: EdgeKind, why: impl Into<String>) -> Self {
        Self {
            to: to.clone().unwrap_or(END.into()),
            kind,
            why: why.into(),
        }
    }
}

struct Task<'a> {
    step: &'a str,
    agent: AgentKind,
    title: String,
    /// What the task asks, without the shared brief. Saved whole next to the answer.
    text: String,
    prompt: String,
    access: Access,
    model: Option<String>,
    session: Option<String>,
    /// What to ask instead when `session` cannot be opened any more.
    fresh: Option<String>,
    /// Whether the agent goes on from here the next time this step runs.
    remember: bool,
}

/// How much of the earlier turns an agent that missed them gets to read.
const EARLIER_TOTAL: usize = 24_000;
const EARLIER_ANSWER: usize = 6_000;

/// Whether `output` already holds `answer`, so the agent that said it knows it.
fn said(output: &str, answer: &str) -> bool {
    output.trim() == answer.trim() || find_json(output)["finish"] == answer
}

impl Run<'_> {
    /// The conversation so far, without what the agent of `session` already knows.
    fn earlier(&self, session: Option<&Session>) -> String {
        let known = session.map_or(0, |s| s.turn);
        let mut missed: Vec<_> = self
            .turns
            .iter()
            .enumerate()
            .skip(known)
            .filter(|(i, turn)| {
                let answer = turn.result.as_ref().map_or("", |(_, text)| text);
                !session.is_some_and(|s| *i == s.turn && said(&s.output, answer))
            })
            .map(|(_, turn)| turn)
            .collect();
        if missed.is_empty() {
            return String::new();
        }
        let mut left = EARLIER_TOTAL;
        let mut parts = vec![];
        while let Some(turn) = missed.pop() {
            let answer = match &turn.result {
                Some((true, text)) => text.clone(),
                Some((false, text)) => format!("(This turn did not finish: {text})"),
                None => "(This turn did not finish.)".into(),
            };
            let mut part = format!(
                "## The person\n\n{}\n\n## The answer\n\n{}",
                shorten(&turn.request, EARLIER_ANSWER),
                shorten(&answer, EARLIER_ANSWER)
            );
            if part.len() > left {
                left = 0;
                part = format!("## The person, in short\n\n{}", title(&turn.request));
            }
            left = left.saturating_sub(part.len());
            parts.push(part);
        }
        parts.reverse();
        let run = match self.project.in_worktree() {
            true => self.folder.display().to_string(),
            false => format!(
                ".motto/runs/{}",
                self.folder.file_name().unwrap_or_default().display()
            ),
        };
        format!(
            "<earlier_in_this_conversation>\nOther agents may have given these answers. \
             The whole conversation is in {run}/.\n\n{}\n\
             </earlier_in_this_conversation>\n\nThe person now replied. Your task:\n\n",
            parts.join("\n\n"),
        )
    }

    /// The session to go on with, and the prompts for it and for starting over.
    fn resume(&self, id: &str, agent: AgentKind, task: &str) -> (Option<String>, String, String) {
        let session = self
            .sessions
            .lock()
            .unwrap()
            .get(&(id.to_owned(), agent))
            .cloned();
        // Otherwise an agent takes its missing work for a mistake.
        let undone = match undo::undone_in(self.folder).as_slice() {
            [] => String::new(),
            files => format!(
                "<undone>\nThe person undid what an earlier turn of this conversation did to \
                 these files. That was on purpose, so do not do it again unless they ask.\n{}\n\
                 </undone>\n\n",
                files.join("\n")
            ),
        };
        let brief = |session: Option<&Session>| {
            let task = format!("{}{undone}{task}", self.earlier(session));
            self.project.brief(self.flow_id, &task)
        };
        let (prompt, fresh) = (brief(session.as_ref()), brief(None));
        (session.map(|s| s.id), prompt, fresh)
    }

    fn walk(&mut self) -> Result<(), String> {
        let flow = self.flow;
        let mut at = flow.start.clone();
        for _ in 0..flow.max_steps {
            if self.control.is_cancelled() {
                return Err(STOPPED.into());
            }
            (self.sink)(Event::StepStarted { step: at.clone() });
            let result = self.step(&at, &flow.steps[&at]);
            let ok = matches!(&result, Ok(m) if m.kind != EdgeKind::Error);
            (self.sink)(Event::StepFinished {
                step: at.clone(),
                ok,
            });
            let Move { to, kind, why } = result?;
            (self.sink)(Event::Moved {
                from: at,
                to: to.clone(),
                kind,
                why,
            });
            if to == END {
                return Ok(());
            }
            at = to;
        }
        Err(format!(
            "Stopped after {} steps. Raise `max_steps` if the loop is meant to run longer.",
            flow.max_steps
        ))
    }

    fn step(&mut self, id: &str, step: &Step) -> Result<Move, String> {
        match step {
            Step::Agent(s) => {
                let result = self.agent(id, s);
                let error = result.as_ref().err().cloned();
                self.record(id, result);
                self.after(id, error, &s.next, &s.on_error)
            }
            Step::Parallel(s) => {
                let this = &*self;
                let results: Vec<_> = std::thread::scope(|scope| {
                    let threads: Vec<_> = s
                        .branches
                        .iter()
                        .map(|branch| {
                            scope.spawn(move || {
                                let Step::Agent(step) = &this.flow.steps[branch] else {
                                    unreachable!("checked when the flow was read");
                                };
                                (this.sink)(Event::StepStarted {
                                    step: branch.clone(),
                                });
                                let result = this.agent(branch, step);
                                let ok = result.is_ok();
                                (this.sink)(Event::StepFinished {
                                    step: branch.clone(),
                                    ok,
                                });
                                result
                            })
                        })
                        .collect();
                    threads.into_iter().map(join).collect()
                });
                let mut errors = Vec::new();
                let mut together = Vec::new();
                for (branch, result) in s.branches.iter().zip(results) {
                    match &result {
                        Ok(reply) => together.push(format!("## {branch}\n\n{}", reply.text)),
                        Err(e) => errors.push(format!("{branch}: {e}")),
                    }
                    self.record(branch, result);
                }
                let reply = Reply {
                    text: together.join("\n\n"),
                    ..Reply::default()
                };
                self.record(id, Ok(reply));
                let error = (!errors.is_empty()).then(|| errors.join("\n"));
                if error.is_some() {
                    self.scope[id]["ok"] = false.into();
                }
                self.after(id, error, &s.next, &s.on_error)
            }
            Step::Manager(s) => {
                let result = self.manage(id, s);
                let error = result.as_ref().err().cloned();
                self.record(id, result);
                self.after(id, error, &s.next, &s.on_error)
            }
            Step::Choice(s) => {
                let scope = self.scope();
                for (i, when) in s.when.iter().enumerate() {
                    let condition = expr::parse(&when.condition)?;
                    if condition.is_true(&scope) {
                        let why = format!("{}  ({})", when.condition, condition.explain(&scope));
                        return Ok(Move::new(&Some(when.next.clone()), EdgeKind::If(i), why));
                    }
                }
                let values: Vec<_> = s
                    .when
                    .iter()
                    .filter_map(|w| Some(expr::parse(&w.condition).ok()?.explain(&scope)))
                    .collect();
                let why = format!("No condition was true  ({})", values.join(", "));
                Ok(Move::new(&Some(s.default.clone()), EdgeKind::Else, why))
            }
            Step::Approval(s) => {
                self.control.answer.lock().unwrap().take();
                let message = expr::render(&s.message, &self.scope());
                (self.sink)(Event::ApprovalNeeded {
                    step: id.into(),
                    message,
                });
                let yes = self.control.wait_for_answer()?;
                self.record(
                    id,
                    Ok(Reply {
                        text: self.answer.clone(),
                        ..Reply::default()
                    }),
                );
                self.scope[id]["ok"] = yes.into();
                Ok(if yes {
                    Move::new(&s.next, EdgeKind::Next, "You approved")
                } else {
                    Move::new(&s.on_reject, EdgeKind::Reject, "You said no")
                })
            }
        }
    }

    fn after(
        &self,
        id: &str,
        error: Option<String>,
        next: &Option<String>,
        on_error: &Option<String>,
    ) -> Result<Move, String> {
        match error {
            None => Ok(Move::new(next, EdgeKind::Next, "Done")),
            Some(e) if self.control.is_cancelled() => Err(e),
            Some(e) if on_error.is_some() => Ok(Move::new(on_error, EdgeKind::Error, e)),
            Some(e) => Err(format!("`{id}` failed. {e}")),
        }
    }

    fn scope(&self) -> Value {
        Value::Object(self.scope.clone())
    }

    /// Stores a result where conditions and templates can see it.
    fn record(&mut self, id: &str, result: Result<Reply, String>) {
        let runs = self
            .scope
            .get(id)
            .and_then(|v| v["runs"].as_u64())
            .unwrap_or(0)
            + 1;
        let ok = result.is_ok();
        let reply = result.unwrap_or_default();
        // JSON is for conditions, such as a review verdict, so it only counts as
        // the answer when there is nothing better.
        let is_json = serde_json::from_str::<Map<String, Value>>(&reply.text).is_ok();
        if ok && (self.answer.is_empty() || !is_json) {
            self.answer = reply.text.clone();
        }
        let entry = json!({
            "ok": ok,
            "runs": runs,
            "json": find_json(&reply.text),
            "files": reply.files,
            "output": reply.text,
        });
        self.scope.insert(id.into(), entry);
    }

    fn agent(&self, id: &str, step: &AgentStep) -> Result<Reply, String> {
        let text = expr::render(&step.prompt, &self.scope());
        let (session, prompt, fresh) = self.resume(id, step.agent, &text);
        self.task(Task {
            step: id,
            agent: step.agent,
            title: title(&text),
            text,
            prompt,
            access: step.access,
            model: step.model.clone(),
            session,
            fresh: Some(fresh),
            remember: true,
        })
    }

    fn task(&self, task: Task) -> Result<Reply, String> {
        let number = self.tasks.next();
        let begun = std::time::Instant::now();
        (self.sink)(Event::TaskStarted {
            task: number,
            step: task.step.into(),
            agent: task.agent,
            model: task.model.clone(),
            title: task.title,
        });
        let stem = format!("{:02}-{}-{}", number + 1, task.step, task.agent.id());
        let _ = fs::write(self.folder.join(format!("{stem}.prompt.md")), &task.text);
        let mut request = Request {
            agent: task.agent,
            prompt: task.prompt,
            folder: self.project.files.clone(),
            access: task.access,
            model: task.model,
            session: task.session,
        };
        let root = format!("{}/", self.project.files.display());
        let ask = |request: &Request| {
            let mut worked = false;
            let cancelled = || self.control.is_cancelled();
            let result = self.runner.run(request, &cancelled, &mut |mut progress| {
                worked = true;
                // Paths inside the project read better without the way to it.
                if let Progress::Action { detail, .. } = &mut progress {
                    *detail = detail.replace(&root, "");
                    if *detail == root.trim_end_matches('/') {
                        detail.clear();
                    }
                    if let Some((end, _)) = detail.char_indices().nth(DETAIL) {
                        detail.truncate(end);
                    }
                }
                (self.sink)(Event::TaskProgress {
                    task: number,
                    progress,
                })
            });
            (result, worked)
        };
        let (mut result, worked) = ask(&request);
        // The agent's tool may have deleted the conversation. If it failed before it did
        // anything, start a new one that reads what was said instead.
        if result.is_err()
            && !worked
            && !self.control.is_cancelled()
            && request.session.take().is_some()
            && let Some(fresh) = task.fresh
        {
            request.prompt = fresh;
            result = ask(&request).0;
        }
        let result = result.map(|mut reply| {
            reply.files = self.keep(number, &reply.files);
            reply
        });
        let session = match &result {
            Ok(reply) if task.remember => reply.session.clone(),
            _ => None,
        };
        if let (Some(id), Ok(reply)) = (&session, &result) {
            let session = Session {
                id: id.clone(),
                turn: self.turns.len(),
                output: reply.text.clone(),
            };
            self.sessions
                .lock()
                .unwrap()
                .insert((task.step.to_owned(), task.agent), session);
        }
        let (output, files) = match &result {
            Ok(reply) => (reply.text.clone(), reply.files.clone()),
            Err(e) => (e.clone(), vec![]),
        };
        let answer = if result.is_ok() { "md" } else { "error.md" };
        let _ = fs::write(self.folder.join(format!("{stem}.{answer}")), &output);
        (self.sink)(Event::TaskFinished {
            task: number,
            ok: result.is_ok(),
            output,
            files,
            seconds: begun.elapsed().as_secs(),
            session,
        });
        result
    }

    /// Copies files an agent left elsewhere into the run, so the project has them.
    fn keep(&self, task: usize, files: &[PathBuf]) -> Vec<PathBuf> {
        files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| {
                let extension = file.extension().unwrap_or_default().to_string_lossy();
                let name = format!("{:02}-{}.{extension}", task + 1, i + 1);
                let target = self.folder.join(name);
                fs::copy(file, &target).ok().map(|_| target)
            })
            .collect()
    }

    fn manage(&self, id: &str, step: &ManagerStep) -> Result<Reply, String> {
        let goal = expr::render(&step.prompt, &self.scope());
        let workers: Vec<_> = step
            .workers
            .iter()
            .map(|w| format!("- \"{}\": {}", w.id(), w.strengths()))
            .collect();
        let first = format!(
            "You manage other agents. Do not do the work yourself: hand it out, check what comes \
             back, and decide what is next.\n\n\
             Agents:\n{}\n\n\
             They share this folder but not your conversation, so give each task everything it \
             needs. Tasks in one reply run at the same time: put work that depends on an earlier \
             result, or changes the same files, in a later round. You have {} rounds.\n\n\
             Reply with only JSON, one of:\n\
             {{\"delegate\": [{{\"agent\": \"...\", \"task\": \"...\"}}]}}\n\
             {{\"finish\": \"the final answer for the person, in Markdown\"}}\n\n\
             Goal:\n{goal}",
            workers.join("\n"),
            step.max_rounds,
        );
        let (mut session, mut prompt, fresh) = self.resume(id, step.agent, &first);
        let mut fresh = Some(fresh);
        let mut files = Vec::new();
        for round in 1..=step.max_rounds + 1 {
            let mut decision = None;
            for _ in 0..2 {
                let reply = self.task(Task {
                    step: id,
                    agent: step.agent,
                    title: format!("Plan round {round}"),
                    text: if round == 1 {
                        goal.clone()
                    } else {
                        prompt.clone()
                    },
                    prompt: prompt.clone(),
                    access: Access::Read,
                    model: step.model.clone(),
                    session: session.clone(),
                    fresh: fresh.take(),
                    remember: true,
                })?;
                session = reply.session;
                match read_decision(&reply.text, &step.workers) {
                    Ok(d) => {
                        decision = Some(d);
                        break;
                    }
                    Err(e) => prompt = format!("{e} Reply again with only the JSON."),
                }
            }
            let tasks = match decision.ok_or("The manager did not give a usable decision.")? {
                Decision::Finish(text) => {
                    return Ok(Reply {
                        text,
                        session,
                        files,
                    });
                }
                Decision::Delegate(_) if round > step.max_rounds => break,
                Decision::Delegate(tasks) => tasks,
            };
            let results: Vec<_> = std::thread::scope(|scope| {
                let threads: Vec<_> = tasks
                    .iter()
                    .map(|(agent, task)| {
                        scope.spawn(move || {
                            self.task(Task {
                                step: id,
                                agent: *agent,
                                title: title(task),
                                text: task.clone(),
                                prompt: self.project.brief(self.flow_id, task),
                                access: step.access,
                                model: None,
                                session: None,
                                fresh: None,
                                // The manager tells its workers all they need.
                                remember: false,
                            })
                        })
                    })
                    .collect();
                threads.into_iter().map(join).collect()
            });
            if self.control.is_cancelled() {
                return Err(STOPPED.into());
            }
            let mut report = String::from("Results:\n");
            for ((agent, task), result) in tasks.iter().zip(results) {
                let heading = format!("\n### {} · {}\n", agent.id(), title(task));
                report.push_str(&heading);
                match result {
                    Ok(reply) => {
                        report.push_str(&reply.text);
                        for file in &reply.files {
                            report.push_str(&format!("\nFile: {}", file.display()));
                        }
                        files.extend(reply.files);
                    }
                    Err(e) => report.push_str(&format!("FAILED: {e}")),
                }
                report.push('\n');
            }
            let left = step.max_rounds - round;
            report.push_str(&if left == 0 {
                "\nNo rounds are left. Reply with the \"finish\" JSON.".to_owned()
            } else {
                format!("\n{left} rounds left. Reply with only the JSON for what is next.")
            });
            prompt = report;
        }
        Err(format!(
            "The manager did not finish within {} rounds.",
            step.max_rounds
        ))
    }
}

fn join(thread: std::thread::ScopedJoinHandle<Result<Reply, String>>) -> Result<Reply, String> {
    thread
        .join()
        .unwrap_or_else(|_| Err("The task crashed.".into()))
}

enum Decision {
    Delegate(Vec<(AgentKind, String)>),
    Finish(String),
}

fn read_decision(text: &str, workers: &[AgentKind]) -> Result<Decision, String> {
    let json = find_json(text);
    if let Some(answer) = json["finish"].as_str() {
        return Ok(Decision::Finish(answer.into()));
    }
    let by_name: HashMap<_, _> = workers.iter().map(|w| (w.id(), *w)).collect();
    let tasks = json["delegate"]
        .as_array()
        .filter(|tasks| !tasks.is_empty())
        .ok_or("That was not a \"delegate\" or \"finish\" object.")?;
    if tasks.len() > 6 {
        return Err("Hand out at most 6 tasks at once.".into());
    }
    tasks
        .iter()
        .map(|t| {
            let name = t["agent"].as_str().unwrap_or_default();
            let agent = by_name
                .get(name)
                .ok_or(format!("There is no agent \"{name}\"."))?;
            let task = t["task"].as_str().filter(|t| !t.trim().is_empty());
            Ok((*agent, task.ok_or("A task was empty.")?.to_owned()))
        })
        .collect::<Result<_, String>>()
        .map(Decision::Delegate)
}

/// The first JSON object in a reply, even with prose or a code fence around it.
fn find_json(text: &str) -> Value {
    text.match_indices('{')
        .take(200)
        .find_map(|(i, _)| {
            serde_json::Deserializer::from_str(&text[i..])
                .into_iter::<Value>()
                .next()?
                .ok()
        })
        .unwrap_or(Value::Null)
}

/// Runs a flow on its own thread and sends events to `sink`.
pub fn spawn(
    job: Job,
    runner: Arc<dyn Runner>,
    sink: impl Fn(Event) + Send + Sync + 'static,
) -> Arc<Control> {
    let control = Arc::new(Control::default());
    if let Some(id) = &job.continues {
        let _ = control.folder.set(job.project.runs_dir().join(id));
    }
    let shared = control.clone();
    std::thread::spawn(move || run(&job, &*runner, &shared, &sink));
    control
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::direct::Direct;
    use crate::library::STARTER_FLOWS;
    use crate::project::tests::temporary;

    /// Answers from a script instead of a real agent.
    struct Fake<F>(F);

    impl<F: Fn(&Request) -> Result<String, String> + Send + Sync> Runner for Fake<F> {
        fn run(
            &self,
            request: &Request,
            _: &dyn Fn() -> bool,
            on_progress: &mut dyn FnMut(Progress),
        ) -> Result<Reply, String> {
            on_progress(Progress::Text("working".into()));
            let text = (self.0)(request)?;
            Ok(Reply {
                text,
                session: Some("s1".into()),
                files: vec![],
            })
        }
    }

    fn play(
        name: &str,
        source: &str,
        approve: bool,
        answer: impl Fn(&Request) -> Result<String, String> + Send + Sync,
    ) -> (Vec<Event>, String) {
        let project = temporary(name);
        let result = play_with(&project, source, approve, answer);
        assert!(project.journal_path().exists());
        result
    }

    /// Runs a flow that answers "ok" in a project that already exists.
    pub(crate) fn play_in(project: &Project, source: &str) -> (Vec<Event>, String) {
        play_with(project, source, true, |_| Ok("ok".into()))
    }

    #[test]
    fn agents_read_the_context_of_their_flow() {
        let project = temporary("engine-flow-context");
        project.set_flow_context("sort", "Only for sort").unwrap();
        project
            .set_flow_context("router", "Only for router")
            .unwrap();
        let source = "name='Sort'\nstart='a'\n[steps.a]\ntype='agent'\nagent='grok'\nprompt='x'\n";
        play_with(&project, source, true, |request| {
            assert!(request.prompt.contains("Only for sort"));
            assert!(!request.prompt.contains("Only for router"));
            Ok("ok".into())
        });
    }

    fn play_with(
        project: &Project,
        source: &str,
        approve: bool,
        answer: impl Fn(&Request) -> Result<String, String> + Send + Sync,
    ) -> (Vec<Event>, String) {
        let job = Job {
            flow: Flow::parse(source).unwrap(),
            flow_id: "sort".into(),
            project: project.clone(),
            input: "the request".into(),
            continues: None,
            worktree: false,
        };
        play_job(&job, approve, &Fake(answer))
    }

    fn play_job(job: &Job, approve: bool, runner: &dyn Runner) -> (Vec<Event>, String) {
        let control = Control::default();
        let events = Mutex::new(vec![]);
        run(job, runner, &control, &|event| {
            if matches!(event, Event::ApprovalNeeded { .. }) {
                control.answer(approve);
            }
            events.lock().unwrap().push(event);
        });
        assert!(
            control
                .folder()
                .is_some_and(|f| f.join("run.json").is_file())
        );
        let events = events.into_inner().unwrap();
        let path = events
            .iter()
            .filter_map(|e| match e {
                Event::Moved { to, .. } => Some(to.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        (events, path)
    }

    #[test]
    fn tells_what_a_turn_changed() {
        let project = temporary("engine-changes");
        let play = |access: &str| {
            let source = format!(
                "name='Sort'\nstart='a'\n[steps.a]\ntype='agent'\nagent='claude'\n\
                 access='{access}'\nprompt='x'\n"
            );
            let (events, _) = play_with(&project, &source, true, |request| {
                fs::write(request.folder.join("made.txt"), format!("1\n2\n{access}")).unwrap();
                Ok("ok".into())
            });
            events
        };
        let events = play("edit");
        let [.., Event::Changed { files, patch }, Event::Finished { .. }] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!((files[0].path.as_str(), files[0].added), ("made.txt", 3));
        // The saved chat has it too.
        let id = patch.parent().unwrap().file_name().unwrap();
        let past = history::load(&project, &id.to_string_lossy());
        let saved = history::Item::Changed {
            files: files.clone(),
            patch: patch.clone(),
        };
        assert!(past.items.contains(&saved));

        // An agent hears that its work was undone, for as long as it is.
        let told = |redo| {
            undo::undo(&project, patch, &["made.txt".into()], redo).unwrap();
            let agents = Agents::default();
            let reply = job(&project, "one", ONE, "more", Some(&id.to_string_lossy()));
            play_job(&reply, true, &agents);
            let asked = agents.asked.lock().unwrap();
            asked[0].prompt.contains("<undone>") && asked[0].prompt.contains("made.txt")
        };
        assert!(told(false));
        assert!(!project.folder.join("made.txt").exists());
        assert!(!told(true));
        // Nothing is compared when no step may write.
        let events = play("read");
        assert!(!events.iter().any(|e| matches!(e, Event::Changed { .. })));
    }

    fn starter(name: &str) -> &'static str {
        STARTER_FLOWS.iter().find(|(n, _)| *n == name).unwrap().1
    }

    #[test]
    fn router_sends_each_kind_to_its_agent() {
        for (kind, agent, path) in [
            ("research", AgentKind::ChatGpt, "route research end"),
            ("image", AgentKind::ChatGpt, "route image end"),
            ("daily", AgentKind::Grok, "route daily end"),
        ] {
            let (events, taken) = play(kind, starter("router"), true, |request| {
                Ok(if request.prompt.contains("Sort this request") {
                    format!("Sure:\n```json\n{{\"kind\": \"{kind}\"}}\n```")
                } else {
                    assert_eq!(request.agent, agent);
                    "the answer".into()
                })
            });
            assert_eq!(taken, path);
            let last = Event::Finished {
                ok: true,
                message: "the answer".into(),
            };
            assert_eq!(events.last(), Some(&last));
        }
    }

    #[test]
    fn review_loop_is_bounded_then_asks() {
        let (_, path) = play("loop", starter("router"), false, |request| {
            Ok(if request.prompt.contains("Sort this request") {
                r#"{"kind":"code"}"#.into()
            } else if request.prompt.contains("Review the current code") {
                r#"{"pass": false, "problems": ["bug"]}"#.into()
            } else {
                "patched".into()
            })
        });
        let once = "code review good_enough ";
        assert_eq!(path, format!("route {}ask_me end", once.repeat(3)));
    }

    #[test]
    fn work_that_could_not_run_is_not_repeated() {
        let play = |name: &str, verdict: &'static str| {
            play(name, starter("router"), false, move |request| {
                Ok(if request.prompt.contains("Sort this request") {
                    r#"{"kind":"code"}"#.into()
                } else if request.prompt.contains("Review the current code") {
                    assert_eq!(request.access, Access::Read);
                    verdict.into()
                } else {
                    assert_eq!(request.access, Access::Auto);
                    "I wrote it".into()
                })
            })
        };
        let (events, path) = play(
            "not-run",
            r#"{"pass": false, "problems": ["a bug"], "not_run": "cargo test: refused"}"#,
        );
        assert_eq!(path, "route code review good_enough not_run end");
        assert!(events.iter().any(|e| matches!(
            e,
            Event::ApprovalNeeded { message, .. }
                if message.contains("cargo test: refused") && message.contains("a bug")
        )));
        // Without bugs there is nothing to ask. The answer itself says what did not run.
        let (_, path) = play(
            "not-run-pass",
            r#"{"pass": true, "problems": [], "not_run": "cargo test: refused"}"#,
        );
        assert_eq!(path, "route code review good_enough end");
    }

    #[test]
    fn the_answer_is_the_work_and_not_the_verdict() {
        let (events, path) = play("verdict", starter("router"), true, |request| {
            Ok(if request.prompt.contains("Sort this request") {
                r#"{"kind":"code"}"#.into()
            } else if request.prompt.contains("Review the current code") {
                r#"{"pass": true, "problems": []}"#.into()
            } else {
                "I wrote it".into()
            })
        });
        assert_eq!(path, "route code review good_enough end");
        assert_eq!(
            events.last(),
            Some(&Event::Finished {
                ok: true,
                message: "I wrote it".into()
            })
        );
    }

    #[test]
    fn a_failed_branch_still_merges() {
        let (events, path) = play(
            "compare",
            starter("compare"),
            true,
            |request| match request.agent {
                AgentKind::Grok => Err("Grok is not signed in".into()),
                _ => Ok(format!("from {}", request.agent.id())),
            },
        );
        assert_eq!(path, "merge end");
        assert!(events.iter().any(
            |e| matches!(e, Event::Moved { kind: EdgeKind::Error, why, .. } if why.contains("grok"))
        ));
    }

    #[test]
    fn manager_delegates_then_finishes() {
        let (events, path) = play("manager", starter("manager"), true, |request| {
            Ok(if request.prompt.contains("You manage other agents") {
                "not json".into()
            } else if request.prompt.contains("Reply again") {
                assert_eq!(request.session.as_deref(), Some("s1"));
                r#"{"delegate":[{"agent":"chatgpt","task":"look it up"},{"agent":"claude","task":"build it"}]}"#.into()
            } else if request.prompt.starts_with("Results:") {
                assert!(request.prompt.contains("worker says hi"));
                r#"{"finish":"all done"}"#.into()
            } else {
                assert_eq!(request.access, Access::Auto);
                "worker says hi".into()
            })
        });
        assert_eq!(path, "end");
        assert_eq!(
            events.last(),
            Some(&Event::Finished {
                ok: true,
                message: "all done".into()
            })
        );
    }

    #[test]
    fn failure_without_on_error_ends_the_run() {
        let (events, path) = play(
            "fail",
            starter("router"),
            true,
            |_| Err("no network".into()),
        );
        assert_eq!(path, "");
        assert!(
            matches!(events.last(), Some(Event::Finished { ok: false, message }) if message.contains("no network"))
        );
    }

    #[test]
    fn endless_loops_stop() {
        let source = "name='x'\nstart='a'\nmax_steps=5\n[steps.a]\ntype='agent'\nagent='grok'\nprompt=''\nnext='a'";
        let (events, _) = play("endless", source, true, |_| Ok("again".into()));
        assert!(
            matches!(events.last(), Some(Event::Finished { ok: false, message }) if message.contains("5 steps"))
        );
    }

    /// Remembers what it was asked, and gives each new conversation its own id.
    #[derive(Default)]
    struct Agents {
        asked: Mutex<Vec<Request>>,
        /// Conversations that cannot be opened any more.
        gone: Vec<&'static str>,
        answer: Option<fn(&Request) -> &'static str>,
    }

    impl Runner for Agents {
        fn run(
            &self,
            request: &Request,
            _: &dyn Fn() -> bool,
            on_progress: &mut dyn FnMut(Progress),
        ) -> Result<Reply, String> {
            let mut asked = self.asked.lock().unwrap();
            asked.push(request.clone());
            if let Some(id) = &request.session
                && self.gone.contains(&id.as_str())
            {
                return Err("No conversation found".into());
            }
            on_progress(Progress::Partial("wor".into()));
            on_progress(Progress::Text("working".into()));
            Ok(Reply {
                text: self
                    .answer
                    .map_or_else(|| format!("answer {}", asked.len()), |f| f(request).into()),
                session: request
                    .session
                    .clone()
                    .or(Some(format!("s{}", asked.len()))),
                files: vec![],
            })
        }
    }

    const ONE: &str =
        "name='One'\nstart='a'\n[steps.a]\ntype='agent'\nagent='claude'\nprompt='{{input}}'\n";
    const TWO: &str =
        "name='Two'\nstart='b'\n[steps.b]\ntype='agent'\nagent='grok'\nprompt='{{input}}'\n";

    fn job(project: &Project, id: &str, source: &str, input: &str, run: Option<&str>) -> Job {
        fs::write(project.flow_path(id), source).unwrap();
        Job {
            flow: Flow::parse(source).unwrap(),
            flow_id: id.into(),
            project: project.clone(),
            input: input.into(),
            continues: run.map(Into::into),
            worktree: false,
        }
    }

    fn only_run(project: &Project) -> String {
        let rows = history::list(project, 10).rows;
        assert_eq!(rows.len(), 1);
        rows[0].id.clone()
    }

    #[test]
    fn a_reply_goes_on_with_the_same_agent() {
        let project = temporary("engine-reply");
        let agents = Agents::default();
        play_job(&job(&project, "one", ONE, "first", None), true, &agents);
        let id = only_run(&project);
        history::archive(&project, &id, true).unwrap();
        play_job(
            &job(&project, "one", ONE, "second", Some(&id)),
            true,
            &agents,
        );
        // It is the same chat, and back in the list.
        assert_eq!(only_run(&project), id);

        let asked = agents.asked.lock().unwrap();
        assert_eq!(asked[0].session, None);
        assert_eq!(asked[1].session.as_deref(), Some("s1"));
        assert!(asked[1].prompt.ends_with("second"));
        // It said the last answer itself, so it is not told again.
        assert!(!asked[1].prompt.contains("answer 1"));

        // Pieces of a message are for the screen only.
        let log = project.runs_dir().join(&id).join("events.jsonl");
        let log = fs::read_to_string(log).unwrap();
        assert!(log.contains("working") && !log.contains("partial"), "{log}");

        let past = history::load(&project, &id);
        assert_eq!(past.request, "first");
        assert_eq!(past.finished, Some((true, "answer 2".into())));
        assert_eq!(past.steps.len(), 1);
        let shape: Vec<_> = past
            .items
            .iter()
            .map(|item| match item {
                history::Item::Task { task, .. } => format!("task {task}"),
                history::Item::Decision { .. } => "move".into(),
                history::Item::Changed { .. } => "changed".into(),
                history::Item::Answer { message, .. } => message.clone(),
                history::Item::Request { text, .. } => text.clone(),
            })
            .collect();
        assert_eq!(
            shape,
            ["task 0", "move", "answer 1", "second", "task 1", "move"]
        );
    }

    #[test]
    fn another_model_goes_on_with_the_same_conversation() {
        let project = temporary("engine-direct");
        let agents = Agents::default();
        let ask = |id: &str, input: &str, run: Option<&str>| {
            let job = Job {
                flow: Direct::parse(id).unwrap().flow("Claude"),
                flow_id: id.into(),
                project: project.clone(),
                input: input.into(),
                continues: run.map(Into::into),
                worktree: false,
            };
            play_job(&job, true, &agents)
        };
        let (events, _) = ask("one:claude", "first", None);
        assert!(matches!(
            events.last(),
            Some(Event::Finished { ok: true, .. })
        ));
        let id = only_run(&project);
        ask("one:claude:opus", "second", Some(&id));
        ask("one:grok", "third", Some(&id));
        ask("one:claude", "fourth", Some(&id));

        let asked = agents.asked.lock().unwrap();
        let sessions: Vec<_> = asked.iter().map(|a| a.session.as_deref()).collect();
        assert_eq!(sessions, [None, Some("s1"), None, Some("s1")]);
        assert_eq!(asked[1].model.as_deref(), Some("opus"));
        assert!(asked[2].prompt.contains("first") && asked[2].prompt.contains("answer 2"));
        assert!(asked[3].prompt.contains("answer 3") && !asked[3].prompt.contains("answer 2"));
        drop(asked);

        ask("one:claude:opus", "fifth", Some(&id));
        let past = history::load(&project, &id);
        assert_eq!(past.flow_id.as_deref(), Some("one:claude:opus"));
        assert!(past.flow.is_ok());
    }

    #[test]
    fn an_agent_reads_the_turns_it_missed() {
        let project = temporary("engine-missed");
        let agents = Agents::default();
        play_job(&job(&project, "one", ONE, "first", None), true, &agents);
        let id = only_run(&project);
        play_job(
            &job(&project, "two", TWO, "second", Some(&id)),
            true,
            &agents,
        );
        play_job(
            &job(&project, "one", ONE, "third", Some(&id)),
            true,
            &agents,
        );

        let asked = agents.asked.lock().unwrap();
        assert_eq!(asked[1].session, None);
        assert!(asked[1].prompt.contains("first") && asked[1].prompt.contains("answer 1"));
        assert_eq!(asked[2].session.as_deref(), Some("s1"));
        assert!(asked[2].prompt.contains("second") && asked[2].prompt.contains("answer 2"));
        assert!(!asked[2].prompt.contains("answer 1"));
        drop(asked);
        let past = history::load(&project, &id);
        assert_eq!(past.flow_id.as_deref(), Some("one"));
    }

    #[test]
    fn a_lost_conversation_starts_over_with_what_was_said() {
        let project = temporary("engine-lost");
        let agents = Agents {
            gone: vec!["s1"],
            ..Agents::default()
        };
        play_job(&job(&project, "one", ONE, "first", None), true, &agents);
        let id = only_run(&project);
        let (events, _) = play_job(
            &job(&project, "one", ONE, "second", Some(&id)),
            true,
            &agents,
        );
        assert!(matches!(
            events.last(),
            Some(Event::Finished { ok: true, .. })
        ));
        let asked = agents.asked.lock().unwrap();
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[2].session, None);
        assert!(asked[2].prompt.contains("answer 1"));
        drop(asked);
        let thread = history::thread(&project, &id).unwrap();
        let key = ("one".to_owned(), "a".to_owned(), AgentKind::Claude);
        assert_eq!(thread.sessions[&key].id, "s3");
        assert_eq!((thread.turns.len(), thread.tasks), (2, 2));
    }

    #[test]
    fn a_manager_remembers_but_its_workers_start_fresh() {
        let project = temporary("engine-manager-reply");
        let agents = Agents {
            answer: Some(|request| {
                if request.prompt.starts_with("Results:") {
                    r#"{"finish":"all done"}"#
                } else if request.prompt.contains("You manage other agents") {
                    r#"{"delegate":[{"agent":"claude","task":"build it"}]}"#
                } else {
                    "built"
                }
            }),
            ..Agents::default()
        };
        let flow = starter("manager");
        play_job(
            &job(&project, "manager", flow, "first", None),
            true,
            &agents,
        );
        let id = only_run(&project);
        play_job(
            &job(&project, "manager", flow, "second", Some(&id)),
            true,
            &agents,
        );
        let asked = agents.asked.lock().unwrap();
        let sessions: Vec<_> = asked.iter().map(|r| r.session.as_deref()).collect();
        assert_eq!(
            sessions,
            [None, None, Some("s1"), Some("s1"), None, Some("s1")]
        );
        assert!(!asked[3].prompt.contains("all done"));
    }

    #[test]
    fn a_run_from_an_older_version_can_go_on() {
        let project = temporary("engine-old-reply");
        let id = "2026-01-01-100000";
        let folder = project.runs_dir().join(id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("input.md"), "old question").unwrap();
        // The last line was cut off.
        let log = "{\"event\":\"task_started\",\"task\":0,\"step\":\"a\",\"agent\":\"claude\",\"title\":\"t\"}\n{\"event\":\"task_fin";
        fs::write(folder.join("events.jsonl"), log).unwrap();
        fs::write(folder.join("01-a-claude.md"), "x").unwrap();
        let agents = Agents::default();
        play_job(&job(&project, "one", ONE, "again", Some(id)), true, &agents);
        assert!(
            agents.asked.lock().unwrap()[0]
                .prompt
                .contains("old question")
        );
        assert!(folder.join("02-a-claude.md").is_file());
        let past = history::load(&project, id);
        assert_eq!(past.request, "old question");
        assert_eq!(past.finished, Some((true, "answer 1".into())));
        let row = &history::list(&project, 10).rows[0];
        assert_eq!(history::age(&row.active).as_deref(), Some("now"));
    }

    #[test]
    fn a_run_that_is_gone_cannot_go_on() {
        let project = temporary("engine-gone-reply");
        let job = job(&project, "one", ONE, "again", Some("2026-01-01-100000"));
        let events = Mutex::new(vec![]);
        run(&job, &Agents::default(), &Control::default(), &|e| {
            events.lock().unwrap().push(e)
        });
        let events = events.into_inner().unwrap();
        assert!(matches!(events[..], [Event::Finished { ok: false, .. }]));
    }
}
