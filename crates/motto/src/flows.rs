//! One project's flows: pick, edit and run them, and read their runs.

mod calls;
pub(crate) mod changed;
mod git;
mod home;
mod mention;
mod motion;
mod name;
mod needs;
mod panel;
mod pick;
mod place;
mod plain;
mod review;
mod shelf;
mod thread;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, ScrollHandle,
    Subscription, Window, px,
};
use gpui_component::input::{EditorState, InputContent, InputEvent, TextareaState};
use gpui_component::{h_resizable, resizable_panel};
use motto_core::agents::{AgentKind, CliRunner, Progress};
use motto_core::changes::Change;
use motto_core::direct::Direct;
use motto_core::engine::{self, Control, Event, Job};
use motto_core::flow::{Edge, EdgeKind};
use motto_core::history::{self, Item, Listing, Past, Summary};
use motto_core::project::Project;

pub use self::needs::{Need, Told, Why};
pub use self::place::Here;
use crate::diagram::{State, Trail};
use crate::github::GitHub;
use crate::models::Models;
use crate::sheet::Sheet;

use changed::Diff;
use mention::{Choice, Mention};
use motion::Motion;
use place::Place;
use review::Review;

/// One line of a run.
enum Entry {
    /// How a turn ended, when another came after it.
    Answer { ok: bool, message: String },
    /// A reply from the person, and the name of the diagram that got it.
    Request { text: String, flow_name: String },
    Task {
        task: usize,
        agent: AgentKind,
        model: Option<String>,
        step: String,
        title: String,
        /// The whole task, when it was saved. Only past runs have it.
        prompt: String,
        /// What the agent did and said so far.
        work: Vec<Progress>,
        /// What it is saying right now, as far as that came in.
        saying: String,
        /// When it started, if it did so here.
        begun: Option<Instant>,
        result: Option<(bool, String)>,
        files: Vec<PathBuf>,
        seconds: Option<u64>,
    },
    /// What the turn changed in the folder. The lines themselves are in `patch`.
    Changed { files: Vec<Change>, patch: PathBuf },
    Decision {
        from: String,
        to: String,
        /// `None` when an old chat did not save it.
        kind: Option<EdgeKind>,
        why: String,
    },
}

/// A part of the chat that can be folded away.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Fold {
    /// The steps of a turn, by its place in the chat.
    Turn(usize),
    /// The work of a task, by its number.
    Task(usize),
    /// Things that a task did in a row, by its number and where they start in its work.
    Group(usize, usize),
    /// The rest of the files that a turn changed, by its place in the chat.
    Files(usize),
}

const ASK: &str = "Ask for anything. Type @ or # to pick a diagram.";

/// How many runs the sidebar lists, and how many more each press adds.
const FIRST_RUNS: usize = 6;
const MORE_RUNS: usize = 20;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Diagram,
    Build,
    Changes,
    Request,
    History,
    Edit,
    Context,
}

/// A run in the conversation: the one started here, or a saved one.
struct RunView {
    /// The flow's file name. `None` when it is not in the project any more.
    flow: Option<String>,
    flow_name: String,
    /// The name of the diagram that got the first message.
    first_flow: String,
    request: String,
    trail: Trail,
    entries: Vec<Entry>,
    /// What the person folded or unfolded.
    open: HashMap<Fold, bool>,
    /// The texts that are still flowing in.
    reveal: motion::Reveal,
    /// How many steps the last diagram has. `None` for a chat that was read from the disk.
    steps: Option<usize>,
    /// When the last turn started, if it did so here.
    begun: Option<Instant>,
    approval: Option<(String, String)>,
    finished: Option<(bool, String)>,
}

/// A chat that was started or replied to here.
struct Chat {
    key: u64,
    control: Arc<Control>,
    view: RunView,
    /// It works in its own worktree, so it is in nobody's way.
    apart: bool,
}

impl Chat {
    /// The name of its folder, once it has one.
    fn id(&self) -> Option<String> {
        let name = self.control.folder()?.file_name()?;
        Some(name.to_string_lossy().into_owned())
    }

    /// `None` when it has ended.
    fn state(&self) -> Option<State> {
        self.view.finished.is_none().then_some({
            if self.view.approval.is_some() {
                State::Waiting
            } else {
                State::Running
            }
        })
    }
}

/// A message that was not sent yet, and who should get it.
struct Draft {
    content: InputContent,
    target: String,
}

/// What is on screen.
enum Shown {
    /// The project's main page.
    Home,
    /// An empty conversation.
    Blank,
    /// One of `chats`, by its key.
    Chat(u64),
    /// A saved chat that nothing works on, with its id.
    Past(Box<(String, RunView)>),
}

/// The person wants to edit the project's shared context.
pub struct OpenContext;

impl EventEmitter<OpenContext> for Flows {}

/// The person wants to see this chat, maybe in a tab of its own.
pub struct OpenRun {
    pub id: String,
    pub apart: bool,
}

impl EventEmitter<OpenRun> for Flows {}

/// What is on screen, for whoever does not need to know more.
#[derive(Clone, Debug, PartialEq)]
pub enum At {
    Home,
    New,
    Chat(String),
}

pub struct Flows {
    project: Project,
    models: Entity<Models>,
    /// The project's shared context, for its main page.
    shared: String,
    choices: Vec<Choice>,
    selected: String,
    /// The one model that gets the message instead of the picked diagram.
    direct: Option<Direct>,
    /// Whether the list of who can answer is open.
    picking: bool,
    /// Whose models that list shows.
    picking_from: AgentKind,
    /// The picked diagram.
    sheet: Entity<Sheet>,
    /// What only this flow's agents read.
    context: Entity<EditorState>,
    input: Entity<TextareaState>,
    /// The chats that are going, and the one on screen if it went on here.
    chats: Vec<Chat>,
    shown: Shown,
    /// Unsent messages, by chat, and those of the main page and of a new chat.
    drafts: HashMap<String, Draft>,
    /// The calls that the history shows in full, by their place in the chat.
    open_calls: HashSet<usize>,
    /// What the changes tab shows of this chat.
    diff: Option<Diff>,
    /// The changes tab shows everything that is not committed instead.
    uncommitted: bool,
    /// The branch, commits and pull request of the folder on screen.
    github: Entity<GitHub>,
    /// What the person does with changes.
    review: Review,
    /// Where the chat on screen works, or a new one will.
    place: Place,
    runs: Listing,
    runs_limit: usize,
    /// The archived chats, while they are listed too.
    archived: Option<Vec<Summary>>,
    /// Counts list reads, so an older read never replaces a newer one.
    listed: u64,
    /// Counts what was asked to be shown, so a slow load never replaces a newer click.
    asked: u64,
    /// Which of those is a saved chat that is still being read.
    loading: Option<u64>,
    /// The chats that ended and were not looked at since, oldest first.
    unseen: Vec<Need>,
    /// The list of diagrams, while one is being mentioned.
    mention: Option<Mention>,
    mention_scroll: ScrollHandle,
    /// Where the mention starts whose list was closed.
    dismissed: Option<usize>,
    /// The message and cursor last looked at.
    typed: (String, usize),
    panel: bool,
    tab: Tab,
    save_error: Option<String>,
    scroll: ScrollHandle,
    motion: Motion,
    _subscriptions: Vec<Subscription>,
}

impl Flows {
    pub fn new(
        project: Project,
        models: Entity<Models>,
        github: Entity<GitHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sheet = cx.new(|cx| Sheet::new(models.clone(), window, cx));
        let context = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .line_number(false)
                .placeholder("What should this flow's agents know?")
        });
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder(ASK)
        });
        let _subscriptions = vec![
            cx.observe(&sheet, |_, _, cx| cx.notify()),
            cx.observe(&models, |_, _, cx| cx.notify()),
            cx.observe(&github, |_, _, cx| cx.notify()),
            cx.subscribe(&context, |this, context, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = context.read(cx).value().to_string();
                    this.save_error = this
                        .project
                        .set_flow_context(&this.selected, &text)
                        .err()
                        .map(|e| format!("Flow context was not saved: {e}"));
                    cx.notify();
                }
            }),
            cx.observe_in(&input, window, |this, _, window, cx| {
                this.follow_typing(window, cx);
            }),
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.start(window, cx);
                }
            }),
        ];
        let mut this = Self {
            choices: vec![],
            project,
            models,
            shared: String::new(),
            selected: String::new(),
            direct: None,
            picking: false,
            picking_from: AgentKind::Claude,
            sheet,
            context,
            input,
            chats: vec![],
            shown: Shown::Home,
            drafts: HashMap::new(),
            open_calls: HashSet::new(),
            diff: None,
            uncommitted: false,
            github,
            review: Review::new(window, cx),
            place: Place::default(),
            runs: Listing::default(),
            runs_limit: FIRST_RUNS,
            archived: None,
            listed: 0,
            asked: 0,
            loading: None,
            unseen: vec![],
            mention: None,
            mention_scroll: ScrollHandle::new(),
            dismissed: None,
            typed: Default::default(),
            panel: true,
            tab: Tab::Diagram,
            save_error: None,
            scroll: ScrollHandle::new(),
            motion: Motion::default(),
            _subscriptions,
        };
        this.refresh(window, cx);
        this.reload_runs(cx);
        this.remember_unread();
        this
    }

    /// Whether what the person writes goes on with the run in the conversation.
    fn replies(&self) -> bool {
        self.shown_id().is_some()
    }

    fn update_placeholder(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = if self.replies() { "Reply" } else { ASK };
        self.input
            .update(cx, |input, cx| input.set_placeholder(text, window, cx));
    }

    pub fn runs(&self) -> &Listing {
        &self.runs
    }

    pub fn panel_open(&self) -> bool {
        self.panel
    }

    pub fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        self.panel = !self.panel;
        cx.notify();
    }

    fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = true;
        self.tab = tab;
        match tab {
            Tab::Diagram | Tab::History => {}
            Tab::Build => self.sheet.update(cx, |sheet, cx| sheet.arrange(window, cx)),
            Tab::Changes => {
                self.latest_changes(cx);
                self.github.update(cx, |github, cx| github.read(cx));
            }
            Tab::Request => self.github.update(cx, |github, cx| github.read_all(cx)),
            Tab::Edit => self.sheet.update(cx, |sheet, cx| sheet.focus(window, cx)),
            Tab::Context => self
                .context
                .update(cx, |editor, cx| editor.focus(window, cx)),
        }
        cx.notify();
    }

    fn select(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.project.flow_path(&name);
        self.sheet
            .update(cx, |sheet, cx| sheet.open(&path, window, cx));
        if self.selected != name {
            let context = self.project.flow_context(&name);
            self.context
                .update(cx, |editor, cx| editor.set_value(context, window, cx));
            self.selected = name;
            self.drop_mention(window, cx);
        }
        self.save_error = None;
        cx.notify();
    }

    /// Reads the diagrams again, because another project or the library may have changed them.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choices = Choice::all(&self.project);
        self.shared = self.project.context();
        self.check_worktrees(cx);
        self.read_place(cx);
        self.mention = None;
        let has = |name: &str| self.choices.iter().any(|c| c.name == name);
        let name = if has(&self.selected) {
            self.selected.clone()
        } else {
            match self.auto() {
                Some(name) => name.to_owned(),
                None => return cx.notify(),
            }
        };
        self.select(name, window, cx);
    }

    /// Starts an empty conversation with this diagram.
    pub fn use_diagram(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(window, cx);
        self.new_chat(window, cx);
        self.aim(name, window, cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn chat(&self, key: u64) -> Option<&Chat> {
        self.chats.iter().find(|chat| chat.key == key)
    }

    /// The conversation on screen, if there is one.
    fn shown(&self) -> Option<&RunView> {
        match &self.shown {
            Shown::Home | Shown::Blank => None,
            Shown::Chat(key) => self.chat(*key).map(|chat| &chat.view),
            Shown::Past(past) => Some(&past.1),
        }
    }

    fn shown_mut(&mut self) -> Option<&mut RunView> {
        match &mut self.shown {
            Shown::Home | Shown::Blank => None,
            Shown::Chat(key) => {
                let mut chats = self.chats.iter_mut();
                chats.find(|chat| chat.key == *key).map(|c| &mut c.view)
            }
            Shown::Past(past) => Some(&mut past.1),
        }
    }

    /// The folder name of the conversation on screen.
    pub fn shown_id(&self) -> Option<String> {
        match &self.shown {
            Shown::Home | Shown::Blank => None,
            Shown::Chat(key) => self.chat(*key)?.id(),
            Shown::Past(past) => Some(past.0.clone()),
        }
    }

    /// `None` while a chat is being read, and until a new one has its folder.
    pub fn at(&self) -> Option<At> {
        if self.loading == Some(self.asked) {
            return None;
        }
        match self.shown {
            Shown::Home => Some(At::Home),
            Shown::Blank => Some(At::New),
            Shown::Chat(_) | Shown::Past(_) => self.shown_id().map(At::Chat),
        }
    }

    /// Whose unsent message is in the box.
    fn draft_key(&self) -> String {
        match self.shown {
            Shown::Home => "home".into(),
            _ => self.shown_id().unwrap_or_default(),
        }
    }

    /// Whether the conversation on screen is going.
    fn shown_state(&self) -> Option<State> {
        match self.shown {
            Shown::Chat(key) => self.chat(key)?.state(),
            _ => None,
        }
    }

    fn is_shown(&self, key: u64) -> bool {
        matches!(self.shown, Shown::Chat(shown) if shown == key)
    }

    pub fn is_home(&self) -> bool {
        matches!(self.shown, Shown::Home)
    }

    pub fn is_blank(&self) -> bool {
        matches!(self.shown, Shown::Blank)
    }

    /// Whether any chat is going, and whether one needs an answer from the person.
    pub fn live(&self) -> Option<State> {
        let mut states = self.chats.iter().filter_map(Chat::state);
        let first = states.next()?;
        let waits = first == State::Waiting || states.any(|s| s == State::Waiting);
        Some(if waits { State::Waiting } else { first })
    }

    /// The same for one chat.
    pub fn live_state(&self, id: &str) -> Option<State> {
        let mut chats = self.chats.iter();
        chats.find(|c| c.id().as_deref() == Some(id))?.state()
    }

    /// Puts something else on screen. What was typed stays with the conversation it was
    /// typed in, and chats that are going go on.
    fn go(
        &mut self,
        shown: Shown,
        flow: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.input.read(cx).content();
        let key = self.draft_key();
        if content.text().trim().is_empty() {
            self.drafts.remove(&key);
        } else {
            let target = self.target();
            self.drafts.insert(key, Draft { content, target });
        }
        self.shown = shown;
        self.rest();
        self.follow(true);
        self.loading = None;
        self.open_calls.clear();
        self.uncommitted = false;
        self.latest_changes(cx);
        self.place.forget();
        self.read_place(cx);
        self.read_review(cx);
        self.forget_ended();

        let (mut draft, picked) = match self.drafts.remove(&self.draft_key()) {
            Some(draft) => (draft.content, Some(draft.target)),
            None => (InputContent::new(""), None),
        };
        // The diagram may be gone by now.
        let known = |name: &String| self.choices.iter().any(|c| c.name == *name);
        let mentioned = draft.tokens().first().map(|t| t.token().id().to_string());
        let mentioned = mentioned.filter(known);
        if mentioned.is_none() {
            draft = InputContent::new(draft.text().clone());
        }
        let picked = picked.filter(|target| Direct::parse(target).is_some() || known(target));
        if let Some(target) = mentioned.or(picked).or(flow) {
            self.aim(target, window, cx);
        }
        self.mention = None;
        self.picking = false;
        self.input.update(cx, |input, cx| {
            let end = draft.text().len();
            input.set_value(draft, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.update_placeholder(window, cx);
        cx.notify();
    }

    /// Ended chats are read from the disk when they are opened again.
    fn forget_ended(&mut self) {
        let shown = match self.shown {
            Shown::Chat(key) => Some(key),
            _ => None,
        };
        self.chats
            .retain(|chat| chat.state().is_some() || Some(chat.key) == shown);
    }

    /// Shows the project's main page.
    pub fn home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let target = self.auto().map(str::to_owned);
        self.go(Shown::Home, target, window, cx);
    }

    /// Shows an empty conversation.
    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let target = self.auto().map(str::to_owned);
        self.go(Shown::Blank, target, window, cx);
        self.focus(window, cx);
    }

    pub fn more_runs(&mut self, cx: &mut Context<Self>) {
        self.runs_limit += MORE_RUNS;
        self.reload_runs(cx);
    }

    /// Reads the list on a background thread, so a long list never stalls the window.
    pub fn reload_runs(&mut self, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let limit = self.runs_limit;
        self.listed += 1;
        let sequence = self.listed;
        let away = self.archived.is_some();
        let task = cx.background_spawn(async move {
            let archived = away.then(|| history::archived(&project));
            (history::list(&project, limit), archived)
        });
        cx.spawn(async move |this, cx| {
            let (list, archived) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.listed == sequence {
                    this.runs = list;
                    this.archived = archived;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Shows a run from the list, and picks its flow.
    pub fn open_run(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let going = self
            .chats
            .iter()
            .find(|c| c.id().as_ref() == Some(&id))
            .map(|chat| (chat.key, chat.view.flow.clone()));
        if let Some((key, flow)) = going {
            self.go(Shown::Chat(key), flow, window, cx);
            return;
        }
        let sequence = self.asked;
        self.loading = Some(sequence);
        let project = self.project.clone();
        let task = cx.background_spawn(async move { history::load(&project, &id) });
        cx.spawn_in(window, async move |this, cx| {
            let past = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.asked != sequence {
                    return;
                }
                // Its diagram may be gone.
                let auto = this.auto().map(str::to_owned);
                let flow = past.flow_id.clone().or(auto);
                let past = Shown::Past(Box::new((past.id.clone(), RunView::saved(past))));
                this.go(past, flow, window, cx);
            });
        })
        .detach();
    }

    /// Sends what is in the message box.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown_state().is_none() {
            self.read_call(window, cx);
        }
        let input = self.message(cx);
        if self.send(input, window, cx) {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Runs the flow, as a reply when a run is in the conversation. Says whether it could.
    fn send(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(flow) = self.target_flow(cx) else {
            return false;
        };
        let target = self.target();
        if self.shown_state().is_some() || input.is_empty() {
            return false;
        }
        let (tx, rx) = async_channel::unbounded();
        let continues = self.shown_id();
        let flow_name = flow.name.clone();
        let steps = Some(flow.steps.len());
        let job = Job {
            flow,
            flow_id: target.clone(),
            project: self.project.clone(),
            input: input.clone(),
            continues: continues.clone(),
            worktree: self.place.wanted(),
        };
        let apart = match continues {
            Some(_) => self.place.shown.is_some(),
            None => job.worktree,
        };
        let earlier = match std::mem::replace(&mut self.shown, Shown::Blank) {
            Shown::Home | Shown::Blank => None,
            Shown::Past(past) => Some(past.1),
            Shown::Chat(key) => {
                let at = self.chats.iter().position(|chat| chat.key == key);
                at.map(|at| self.chats.remove(at).view)
            }
        };
        let run = match earlier.filter(|_| continues.is_some()) {
            Some(mut run) => {
                run.reply(input, &flow_name);
                run.flow = Some(target);
                run.flow_name = flow_name;
                run.steps = steps;
                run
            }
            None => RunView {
                flow: Some(target),
                first_flow: flow_name.clone(),
                flow_name,
                request: input,
                trail: Trail::default(),
                entries: vec![],
                open: HashMap::new(),
                reveal: HashMap::new(),
                steps,
                begun: Some(Instant::now()),
                approval: None,
                finished: None,
            },
        };
        let control = engine::spawn(job, Arc::new(CliRunner), move |event| {
            let _ = tx.send_blocking(event);
        });
        self.asked += 1;
        let key = self.asked;
        self.chats.push(Chat {
            key,
            control,
            view: run,
            apart,
        });
        self.place.sent(continues.is_none());
        self.shown = Shown::Chat(key);
        self.follow(false);
        self.input
            .update(cx, |input, cx| input.set_placeholder("Reply", window, cx));
        let new = continues.is_none();
        cx.spawn(async move |this, cx| {
            let mut first = true;
            while let Ok(event) = rx.recv().await {
                // Words come in faster than they can be drawn, so they are taken together.
                let mut events = vec![event];
                while let Ok(event) = rx.try_recv() {
                    events.push(event);
                }
                // The run's folder exists once it says something, so list it then.
                let began = std::mem::take(&mut first);
                let ended = |event: &Event| matches!(event, Event::Finished { .. });
                let list = began || events.iter().any(ended);
                let told = this.update(cx, |this, cx| {
                    for event in events {
                        this.apply(key, event, cx);
                    }
                    if list {
                        this.reload_runs(cx);
                    }
                    if began && new {
                        this.name_chat(key, cx);
                    }
                });
                if told.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        })
        .detach();
        // The times on screen count up while the chat goes.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let going = this.update(cx, |this, cx| {
                    cx.notify();
                    this.chat(key).is_some_and(|chat| chat.state().is_some())
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        true
    }

    /// Stops the chat on screen.
    fn stop(&self) {
        if let Shown::Chat(key) = self.shown
            && let Some(chat) = self.chat(key)
        {
            chat.control.cancel();
        }
    }

    fn apply(&mut self, key: u64, event: Event, cx: &mut Context<Self>) {
        let shown = self.is_shown(key);
        let mut folds = None;
        let Some(chat) = self.chats.iter_mut().find(|chat| chat.key == key) else {
            return;
        };
        let (control, run) = (&chat.control, &mut chat.view);
        let news = matches!(event, Event::ApprovalNeeded { .. } | Event::Finished { .. });
        match event {
            // `start` showed the reply already.
            Event::Asked { .. } => {}
            Event::Placed { .. } => {
                if self.is_shown(key) {
                    self.read_place(cx);
                    self.read_review(cx);
                }
            }
            Event::StepStarted { step } => {
                run.trail.steps.insert(step, State::Running);
            }
            Event::StepFinished { step, ok } => {
                let state = match ok {
                    true => State::Done,
                    false if control.is_cancelled() => State::Stopped,
                    false => State::Failed,
                };
                run.trail.steps.insert(step, state);
            }
            Event::Moved {
                from,
                to,
                kind,
                why,
            } => {
                run.trail.taken.insert(Edge {
                    from: from.clone(),
                    to: to.clone(),
                    kind,
                });
                run.entries.push(Entry::Decision {
                    from,
                    to,
                    kind: Some(kind),
                    why,
                });
            }
            Event::TaskStarted {
                task,
                step,
                agent,
                model,
                title,
            } => run.entries.push(Entry::Task {
                task,
                agent,
                model,
                step,
                title,
                prompt: String::new(),
                work: vec![],
                saying: String::new(),
                begun: Some(Instant::now()),
                result: None,
                files: vec![],
                seconds: None,
            }),
            Event::TaskProgress {
                task: number,
                progress,
            } => {
                for entry in &mut run.entries {
                    if let Entry::Task {
                        task, work, saying, ..
                    } = entry
                        && *task == number
                    {
                        let text = matches!(progress, Progress::Text(_) | Progress::Partial(_));
                        if shown && text && saying.is_empty() {
                            run.reveal.insert((number, work.len()), 0);
                        }
                        match &progress {
                            Progress::Partial(more) => saying.push_str(more),
                            Progress::Text(_) => {
                                saying.clear();
                                work.push(progress.clone());
                            }
                            Progress::Action { .. } => work.push(progress.clone()),
                        }
                    }
                }
            }
            Event::TaskFinished {
                task: number,
                ok,
                output,
                files: made,
                seconds: took,
                ..
            } => {
                for entry in &mut run.entries {
                    if let Entry::Task {
                        task,
                        work,
                        saying,
                        result,
                        files,
                        seconds,
                        ..
                    } = entry
                        && *task == number
                    {
                        // It was stopped in the middle of a sentence.
                        if !saying.is_empty() {
                            work.push(Progress::Text(std::mem::take(saying)));
                        }
                        *result = Some((ok, output.clone()));
                        *files = made.clone();
                        *seconds = Some(took);
                    }
                }
            }
            Event::Changed { files, patch } => {
                // Only the turn's last word on it counts.
                let mut turn = run.entries.len();
                while turn > 0 && !matches!(run.entries[turn - 1], Entry::Request { .. }) {
                    turn -= 1;
                    if matches!(run.entries[turn], Entry::Changed { .. }) {
                        run.entries.remove(turn);
                    }
                }
                if !files.is_empty() {
                    run.entries.push(Entry::Changed { files, patch });
                }
                if self.is_shown(key) {
                    // New changes matter more than older ones that were picked.
                    self.diff = None;
                    self.latest_changes(cx);
                    self.read_review(cx);
                }
            }
            Event::ApprovalNeeded { step, message } => {
                run.trail.steps.insert(step.clone(), State::Waiting);
                run.approval = Some((step, message));
            }
            Event::Finished { ok, message } => {
                run.approval = None;
                run.finished = Some((ok, message));
                // The work folds away, so the answer is what is left to read.
                let replies = run.entries.iter();
                let turn = replies
                    .filter(|e| matches!(e, Entry::Request { .. }))
                    .count();
                if ok && shown && !run.open.contains_key(&Fold::Turn(turn)) {
                    folds = Some(Fold::Turn(turn));
                }
                if self.is_shown(key) {
                    self.read_place(cx);
                }
            }
        }
        if let Some(turn) = folds {
            self.fold_softly(turn, false, cx);
        }
        if news {
            self.tell(key, cx);
        }
        self.forget_ended();
        cx.notify();
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Shown::Chat(key) = self.shown else { return };
        if let Some(chat) = self.chats.iter_mut().find(|chat| chat.key == key)
            && let Some((step, _)) = chat.view.approval.take()
        {
            chat.view.trail.steps.insert(step, State::Running);
            chat.control.answer(yes);
            cx.notify();
        }
    }
}

impl RunView {
    /// Adds what the person wrote, and gets ready for another turn.
    fn reply(&mut self, text: String, flow_name: &str) {
        for entry in &mut self.entries {
            // Nothing works on an earlier turn any more.
            if let Entry::Task { result, .. } = entry
                && result.is_none()
            {
                *result = Some((false, engine::STOPPED.into()));
            }
        }
        if let Some((ok, message)) = self.finished.take() {
            self.entries.push(Entry::Answer { ok, message });
        }
        self.entries.push(Entry::Request {
            text,
            flow_name: flow_name.into(),
        });
        self.approval = None;
        self.begun = Some(Instant::now());
        self.trail = Trail::default();
    }

    fn saved(past: Past) -> Self {
        let trail = match &past.flow {
            Ok(flow) => {
                let (steps, taken) = history::trail(&past, flow);
                let state = |id: &String, ok| match ok {
                    Some(true) => State::Done,
                    _ if past.stopped.contains(id) => State::Stopped,
                    _ => State::Failed,
                };
                Trail {
                    steps: steps
                        .into_iter()
                        .map(|(id, ok)| {
                            let state = state(&id, ok);
                            (id, state)
                        })
                        .collect(),
                    taken,
                }
            }
            Err(_) => Trail::default(),
        };
        let entries = past
            .items
            .into_iter()
            .map(|item| match item {
                Item::Answer { ok, message } => Entry::Answer { ok, message },
                Item::Changed { files, patch } => Entry::Changed { files, patch },
                Item::Request { text, flow_name } => Entry::Request { text, flow_name },
                Item::Decision {
                    from,
                    to,
                    kind,
                    why,
                } => Entry::Decision {
                    from,
                    to,
                    kind,
                    why,
                },
                Item::Task {
                    task,
                    agent,
                    model,
                    step,
                    title,
                    prompt,
                    work,
                    result,
                    files,
                    seconds,
                } => Entry::Task {
                    task,
                    agent,
                    model,
                    step,
                    title,
                    prompt,
                    work,
                    saying: String::new(),
                    begun: None,
                    result,
                    files,
                    seconds,
                },
            })
            .collect();
        Self {
            flow: past.flow_id,
            flow_name: past.flow_name,
            first_flow: past.first_flow,
            request: past.request,
            trail,
            entries,
            open: HashMap::new(),
            reveal: HashMap::new(),
            steps: None,
            begun: None,
            approval: None,
            finished: past.finished,
        }
    }
}

impl Drop for Flows {
    fn drop(&mut self) {
        for chat in &self.chats {
            chat.control.cancel();
        }
    }
}

impl Render for Flows {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_home() {
            return self.home_page(cx);
        }
        self.keep_moving(window, cx);
        h_resizable("flows")
            .child(
                resizable_panel()
                    .size_range(px(380.)..gpui::Pixels::MAX)
                    .child(self.conversation(cx)),
            )
            .child(
                resizable_panel()
                    .visible(self.panel)
                    .size(px(520.))
                    .size_range(px(320.)..px(1100.))
                    .child(self.side_panel(cx)),
            )
            .into_any_element()
    }
}
