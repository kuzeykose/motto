//! The branch, commits and pull request of the folder that the shown chat works in. Shown around
//! the message box and in the side panel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::popover::Popover;
use gpui_component::text::TextView;
use gpui_component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use motto_core::changes::{Change, FileDiff, Line};
use motto_core::github::{self, File, Info, PullRequest, Status, Way};

use crate::flows::changed::{LINES, code_box, code_line, counts, gap, name};
use crate::flows::{Flows, Here};
use crate::ui;

/// GitHub is not asked again on its own before this.
const FRESH: Duration = Duration::from_secs(60);

/// What one press can do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Commit,
    CommitPush,
    CommitRequest,
    Push,
    Request,
    Pull,
    /// Gets what is new on the base branch.
    Update,
    /// Opens the base branch.
    Leave,
}

/// What can be done, with the most likely thing first. `takes` is how many files a commit would
/// have.
fn acts(
    status: &Status,
    info: Option<&Result<Info, String>>,
    base: &str,
    takes: usize,
) -> Vec<Act> {
    let Some(branch) = status.branch.as_deref().filter(|_| !status.unfinished) else {
        return vec![];
    };
    let request = info.and_then(|info| info.as_ref().ok()?.request.as_ref());
    let merged = request.is_some_and(|request| request.merged);
    let on_base = branch == base;
    let behind = status.behind > 0;
    let up = status.remote.is_some() && !behind;
    // When GitHub could not be asked, pressing it says why.
    let asks = info.is_some()
        && status.repository.is_some()
        && !behind
        && !base.is_empty()
        && request.is_none_or(|request| request.merged);
    let list = [
        (Act::CommitPush, takes > 0 && up),
        (Act::Commit, takes > 0),
        // On the base branch it makes a new one, which older commits here would come along to.
        (
            Act::CommitRequest,
            takes > 0 && asks && (!on_base || status.ahead == 0),
        ),
        (Act::Pull, behind),
        (Act::Push, status.ahead > 0 && up && !merged),
        (
            Act::Request,
            asks && !on_base && status.over_base > 0 && !merged,
        ),
        (Act::Leave, merged),
        (Act::Update, status.under_base > 0 && !on_base && !merged),
    ];
    list.into_iter()
        .filter(|(_, can)| *can)
        .map(|(act, _)| act)
        .collect()
}

/// What is open right now.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    /// The other actions, next to the button in this place.
    Acts(&'static str),
    Branches,
    Merge(Way),
}

/// One folder, and what is known and written about it.
#[derive(Default)]
struct Page {
    /// `None` until it is read, `Some(Ok(None))` without a repository.
    status: Option<Result<Option<Status>, String>>,
    /// The lines of the files that are not committed.
    lines: Vec<(Change, FileDiff)>,
    info: Option<Result<Info, String>>,
    /// GitHub is being asked right now.
    asking: bool,
    /// When it answered last.
    heard: Option<Instant>,
    /// What is being done right now.
    busy: Option<&'static str>,
    /// How the last thing went.
    said: Option<Result<String, String>>,
    /// Files the person ticked or unticked.
    ticked: HashMap<String, bool>,
    /// Files whose lines the person folded or unfolded.
    unfolded: HashMap<String, bool>,
    /// Counts reads, so an older one never replaces a newer one.
    read: u64,
    /// The unsent message, while another folder is on screen.
    message: String,
}

impl Page {
    fn status(&self) -> Option<&Status> {
        self.status.as_ref()?.as_ref().ok()?.as_ref()
    }

    fn takes(&self, file: &File) -> bool {
        let ticked = self.ticked.get(&file.path).copied();
        ticked.unwrap_or_else(|| !file.may_be_secret())
    }

    fn base(&self) -> Option<&str> {
        let known = self.info.as_ref().and_then(|info| info.as_ref().ok());
        let known = known.map(|info| info.base.as_str());
        known
            .filter(|base| !base.is_empty())
            .or(self.status()?.base.as_deref())
    }
}

pub struct GitHub {
    flows: Option<Entity<Flows>>,
    here: Option<Here>,
    pages: HashMap<PathBuf, Page>,
    open: Option<Open>,
    message: Entity<TextareaState>,
    /// Finds a branch, or names a new one.
    name: Entity<TextareaState>,
}

fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

impl GitHub {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 1)
                .submit_on_enter(true)
                .placeholder("Find a branch, or name a new one")
        });
        cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.open_named(window, cx),
            _ => cx.notify(),
        })
        .detach();
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .placeholder("Commit message. Leave it empty and Claude writes one.")
        });
        Self {
            message,
            name,
            open: None,
            flows: None,
            here: None,
            pages: HashMap::new(),
        }
    }

    fn folder(&self) -> Option<PathBuf> {
        Some(self.here.as_ref()?.folder.clone())
    }

    fn page(&self) -> Option<&Page> {
        self.pages.get(&self.here.as_ref()?.folder)
    }

    fn page_mut(&mut self) -> Option<&mut Page> {
        self.pages.get_mut(&self.here.as_ref()?.folder)
    }

    /// Follows the chat on screen to its folder, and reads it again when something happened.
    pub fn follow(&mut self, flows: &Entity<Flows>, window: &mut Window, cx: &mut Context<Self>) {
        let here = flows.read(cx).here();
        self.flows = Some(flows.clone());
        if self.here.as_ref() == Some(&here) {
            return;
        }
        if self.folder().as_ref() != Some(&here.folder) {
            let message = self.message.read(cx).value().to_string();
            if let Some(page) = self.page_mut() {
                page.message = message;
            }
            let page = self.pages.entry(here.folder.clone()).or_default();
            let message = std::mem::take(&mut page.message);
            self.message
                .update(cx, |field, cx| field.set_value(message, window, cx));
            self.open = None;
        }
        self.here = Some(here);
        self.read(cx);
    }

    /// Reads what git knows. GitHub is asked too when its last answer is old.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let heard = self.page().and_then(|page| page.heard);
        self.look(heard.is_none_or(|then| then.elapsed() > FRESH), cx);
    }

    /// Asks GitHub in any case.
    pub fn read_all(&mut self, cx: &mut Context<Self>) {
        self.look(true, cx);
    }

    fn look(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(folder) = self.folder() else { return };
        let page = self.pages.entry(folder.clone()).or_default();
        page.read += 1;
        // A newer short read takes over the answer that a longer one is waiting for.
        let all = all || page.asking;
        page.asking = all;
        let read = page.read;
        cx.spawn(async move |this, cx| {
            let of = folder.clone();
            let task = cx.background_spawn(async move { look_at(&of) });
            let (status, lines) = task.await;
            let seen = status.as_ref().ok().cloned().flatten();
            let put = |this: &mut Self, f: &mut dyn FnMut(&mut Page)| match this
                .pages
                .get_mut(&folder)
                .filter(|page| page.read == read)
            {
                Some(page) => {
                    f(page);
                    true
                }
                None => false,
            };
            let current = this.update(cx, |this, cx| {
                cx.notify();
                put(this, &mut |page| {
                    let branch = |status: Option<&Status>| status.and_then(|s| s.branch.clone());
                    if branch(page.status()) != branch(seen.as_ref()) {
                        page.info = None;
                    }
                    page.status = Some(status.clone());
                    page.lines = lines.clone();
                    if seen.is_none() {
                        page.asking = false;
                    }
                })
            });
            let Some(seen) = seen.filter(|_| all && current.unwrap_or(false)) else {
                return;
            };
            let of = folder.clone();
            let task = cx.background_spawn(async move {
                // When it cannot be reached, the next answer says so.
                let _ = github::fetch(&of, &seen);
                let info = seen.repository.is_some().then(|| github::info(&of, &seen));
                (look_at(&of), info)
            });
            let ((status, lines), info) = task.await;
            let _ = this.update(cx, |this, cx| {
                put(this, &mut |page| {
                    page.asking = false;
                    page.status = Some(status.clone());
                    page.lines = lines.clone();
                    page.info = info.clone();
                    page.heard = Some(Instant::now());
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Does something in the background, says how it went, then reads everything again.
    fn work(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        job: impl FnOnce(PathBuf, Status) -> Result<String, String> + Send + 'static,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
    ) {
        let Some(folder) = self.folder() else { return };
        let Some(page) = self.page_mut().filter(|page| page.busy.is_none()) else {
            return;
        };
        let Some(status) = page.status().cloned() else {
            return;
        };
        page.busy = Some(what);
        page.said = None;
        self.open = None;
        let of = folder.clone();
        let task = cx.background_spawn(async move { job(of, status) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let went = result.is_ok();
                if let Some(page) = this.pages.get_mut(&folder) {
                    page.busy = None;
                    page.said = Some(result);
                }
                if this.folder().as_ref() == Some(&folder) {
                    if went {
                        done(this, window, cx);
                    }
                    this.read_all(cx);
                } else if let Some(page) = this.pages.get_mut(&folder)
                    && went
                {
                    // What was written there has been used.
                    page.message.clear();
                }
                // The chat's own commit button names the branch.
                if let Some(flows) = this.flows.clone() {
                    flows.update(cx, |flows, cx| flows.read_review(cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn value(&self, field: &Entity<TextareaState>, cx: &Context<Self>) -> String {
        field.read(cx).value().trim().to_owned()
    }

    fn clear(field: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        field.update(cx, |field, cx| field.set_value("", window, cx));
    }

    /// The files that a commit gets.
    fn taken(&self) -> Vec<File> {
        let Some(page) = self.page() else {
            return vec![];
        };
        let files = page.status().map(|s| s.files.as_slice()).unwrap_or(&[]);
        files.iter().filter(|f| page.takes(f)).cloned().collect()
    }

    fn acts(&self) -> Vec<Act> {
        let Some((page, status)) = self.page().and_then(|p| Some((p, p.status()?))) else {
            return vec![];
        };
        let base = page.base().unwrap_or_default();
        let mut acts = acts(status, page.info.as_ref(), base, self.taken().len());
        if self.here.as_ref().is_some_and(|here| here.apart) {
            // A worktree keeps its own branch.
            acts.retain(|act| *act != Act::Leave);
        }
        acts
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.open = None;
        let base = self.page().and_then(|page| page.base());
        let base = base.unwrap_or_default().to_owned();
        match act {
            Act::Commit | Act::CommitPush => self.commit(act == Act::CommitPush, window, cx),
            Act::CommitRequest | Act::Request => {
                self.open_request(act == Act::CommitRequest, base, window, cx)
            }
            Act::Push => self.push(window, cx),
            Act::Pull => self.pull(window, cx),
            Act::Update => self.update_from(base, window, cx),
            Act::Leave => self.go_to(base, window, cx),
        }
    }

    /// The files of a commit, its message, and what to say about files that were left out.
    fn draft(&self, cx: &Context<Self>) -> (Vec<File>, String, String) {
        let page = self.page();
        let files = page.and_then(Page::status).map(|s| s.files.as_slice());
        let left: Vec<_> = files
            .unwrap_or(&[])
            .iter()
            .filter(|f| f.may_be_secret() && page.is_some_and(|page| !page.takes(f)))
            .map(|f| f.path.as_str())
            .collect();
        let left = match left.is_empty() {
            true => String::new(),
            false => format!(
                " Left out, because it may hold passwords or keys: {}.",
                left.join(", ")
            ),
        };
        (self.taken(), self.value(&self.message, cx), left)
    }

    fn committed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Self::clear(&self.message, window, cx);
        if let Some(page) = self.page_mut() {
            page.ticked.clear();
        }
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (files, message, left) = self.draft(cx);
        if files.is_empty() || self.refuses(cx) {
            return;
        }
        self.work(
            "Committing…",
            cx,
            move |folder, status| {
                let message = written(&folder, &files, message)?;
                let paths: Vec<_> = files.into_iter().map(|f| f.path).collect();
                let n = github::commit_files(&folder, &status, &paths, &message)?;
                let title = message.lines().next().unwrap_or_default();
                let done = format!("Committed {}: {title}", count(n, "file"));
                Ok(match push.then(|| github::push(&folder, &status)) {
                    None => format!("{done}.{left}"),
                    Some(Ok(())) => format!("{done}. Pushed too.{left}"),
                    // The commit is there, so its message is used up.
                    Some(Err(why)) => format!("{done}. It was not pushed: {why}{left}"),
                })
            },
            Self::committed,
            window,
        );
    }

    /// Opens a pull request, for the files that are not committed too when `commit` says so.
    fn open_request(
        &mut self,
        commit: bool,
        base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.page_mut()
            && let Some(Err(why)) = &page.info
        {
            page.said = Some(Err(why.clone()));
            return cx.notify();
        }
        let (files, message, left) = self.draft(cx);
        if commit && (files.is_empty() || self.refuses(cx)) {
            return;
        }
        let left = if commit { left } else { String::new() };
        self.work(
            "Creating the pull request…",
            cx,
            move |folder, mut status| {
                if commit {
                    let message = written(&folder, &files, message)?;
                    if status.branch.as_ref() == Some(&base) {
                        let name = github::name_for(&folder, &message);
                        github::new_branch(&folder, &name)?;
                        status.branch = Some(name);
                    }
                    let paths: Vec<_> = files.into_iter().map(|f| f.path).collect();
                    github::commit_files(&folder, &status, &paths, &message)?;
                }
                let (title, text) = github::suggest_request(&folder, &status, &base)?;
                github::open_request(&folder, &status, &base, &title, &text)?;
                Ok(format!("The pull request is open.{left}"))
            },
            move |this, window, cx| {
                if commit {
                    this.committed(window, cx);
                }
                if let Some(flows) = this.flows.clone() {
                    // Afterwards, since it asks this for the pull request.
                    window.defer(cx, move |window, cx| {
                        flows.update(cx, |flows, cx| flows.show_request(window, cx));
                    });
                }
            },
            window,
        );
    }

    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work(
            "Pushing…",
            cx,
            |folder, status| github::push(&folder, &status).map(|()| "Pushed.".into()),
            |_, _, _| {},
            window,
        );
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work(
            "Getting commits…",
            cx,
            |folder, status| github::pull(&folder, &status).map(|()| "Up to date.".into()),
            |_, _, _| {},
            window,
        );
    }

    fn update_from(&mut self, base: String, window: &mut Window, cx: &mut Context<Self>) {
        self.work(
            "Getting commits…",
            cx,
            move |folder, status| {
                github::update(&folder, &status, &base)?;
                Ok(format!(
                    "This branch has everything from {base} now. Push it to update GitHub."
                ))
            },
            |_, _, _| {},
            window,
        );
    }

    fn new_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.value(&self.name, cx).replace(' ', "-");
        if name.is_empty() || self.refuses(cx) {
            return;
        }
        self.work(
            "Making the branch…",
            cx,
            move |folder, _| {
                github::new_branch(&folder, &name)?;
                Ok(format!(
                    "You are on the new branch {name}. It is only here so far."
                ))
            },
            |this, window, cx| Self::clear(&this.name, window, cx),
            window,
        );
    }

    fn switch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.work(
            "Opening the branch…",
            cx,
            move |folder, _| {
                github::switch(&folder, &name)?;
                Ok(format!("You are on {name}."))
            },
            |_, _, _| {},
            window,
        );
    }

    fn go_to(&mut self, base: String, window: &mut Window, cx: &mut Context<Self>) {
        self.work(
            "Opening the branch…",
            cx,
            move |folder, status| {
                github::go_to(&folder, &status, &base)?;
                Ok(format!("You are on {base}, with everything from GitHub."))
            },
            |_, _, _| {},
            window,
        );
    }

    fn merge(
        &mut self,
        request: PullRequest,
        way: Way,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.work(
            "Merging…",
            cx,
            move |folder, status| {
                github::merge_request(&folder, &status, &request, way)?;
                Ok(format!("GitHub accepted the merge of #{}.", request.number))
            },
            |_, _, _| {},
            window,
        );
    }

    /// Opens the branch that was typed, or makes it.
    fn open_named(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.value(&self.name, cx);
        let others = self.page().and_then(Page::status).map(|s| &s.others);
        if others.is_some_and(|others| others.contains(&name)) {
            self.switch(name, window, cx);
        } else {
            self.new_branch(window, cx);
        }
    }

    /// Why files here cannot be touched right now, as far as the last drawing knows.
    fn blocked(&self) -> Option<&'static str> {
        let page = self.page()?;
        if page.busy.is_some() {
            return Some("One moment");
        }
        if page.status().is_some_and(|status| status.unfinished) {
            return Some("Finish the merge that was started first");
        }
        self.here.as_ref()?.blocked
    }

    /// The same, asked at the moment of a press.
    fn refuses(&self, cx: &Context<Self>) -> bool {
        let flows = self.flows.as_ref();
        self.blocked().is_some() || flows.is_some_and(|f| f.read(cx).here().blocked.is_some())
    }

    fn set_open(&mut self, open: Option<Open>, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open == Some(Open::Branches) {
            Self::clear(&self.name, window, cx);
            self.name.update(cx, |name, cx| name.focus(window, cx));
        }
        cx.notify();
    }

    /// How many files are not committed, and their lines.
    pub fn totals(&self) -> Option<(usize, usize, usize)> {
        let page = self.page()?;
        let files = page.status()?.files.len();
        let sum = |of: fn(&Change) -> usize| page.lines.iter().map(|(c, _)| of(c)).sum();
        (files > 0).then(|| (files, sum(|c| c.added), sum(|c| c.removed)))
    }

    pub fn request(&self) -> Option<&PullRequest> {
        self.page()?.info.as_ref()?.as_ref().ok()?.request.as_ref()
    }

    /// How the last thing went, or what is in the way.
    pub fn line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.page()?;
        let danger = cx.theme().danger;
        let unfinished = page.status().is_some_and(|status| status.unfinished);
        let (text, bad) = match &page.said {
            Some(Ok(text)) => (text.clone(), false),
            Some(Err(why)) => (why.clone(), true),
            None if unfinished => (
                "Somebody started a merge here and did not finish it. Finish or stop it in a \
                 terminal."
                    .into(),
                true,
            ),
            None => return None,
        };
        let close = ui::icon_button("git-said", "x", "Hide this").on_click(cx.listener(
            |this, _, _, cx| {
                if let Some(page) = this.page_mut() {
                    page.said = None;
                }
                cx.notify();
            },
        ));
        Some(
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .when(bad, |d| d.text_color(danger))
                        .child(text),
                )
                .when(page.said.is_some(), |d| d.child(close))
                .into_any_element(),
        )
    }

    fn label(&self, act: Act) -> String {
        let page = self.page();
        let base = page.and_then(Page::base).unwrap_or_default();
        match act {
            Act::Commit => "Commit".into(),
            Act::CommitPush => "Commit & Push".into(),
            Act::CommitRequest => "Commit & Create PR".into(),
            Act::Push => "Push".into(),
            Act::Request => "Create PR".into(),
            Act::Pull => "Pull".into(),
            Act::Update => format!("Update from {base}"),
            Act::Leave => format!("Go to {base}"),
        }
    }

    fn about(&self, act: Act) -> String {
        let page = self.page();
        let status = page.and_then(Page::status).cloned().unwrap_or_default();
        let base = page.and_then(Page::base).unwrap_or_default();
        let branch = status.branch.as_deref().unwrap_or_default();
        let files = count(self.taken().len(), "file");
        let public = matches!(page.and_then(|p| p.info.as_ref()), Some(Ok(info)) if info.public);
        let seen = match public {
            true => ". The repository is public, so everyone can see it",
            false => "",
        };
        match act {
            Act::Commit => format!("Commit {files} to {branch}"),
            Act::CommitPush => format!("Commit {files} to {branch} and push{seen}"),
            Act::CommitRequest if branch == base => {
                format!("Commit {files} to a new branch and ask to merge it into {base}{seen}")
            }
            Act::CommitRequest | Act::Request => {
                format!("Push {branch} and ask to merge it into {base}{seen}")
            }
            Act::Push => format!("Push {} to {branch}{seen}", count(status.ahead, "commit")),
            Act::Pull => format!("Get {} from GitHub", count(status.behind, "commit")),
            Act::Update => format!(
                "Get {} from {base} into this branch",
                count(status.under_base, "commit")
            ),
            Act::Leave => format!("Open {base} here, with what was merged"),
        }
    }

    /// The most likely action, with the others behind an arrow. `at` says where it is.
    pub fn act_button(&self, at: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.page()?;
        let acts = self.acts();
        let theme = cx.theme();
        let (border, back, muted) = (theme.border, theme.popover, theme.muted_foreground);
        let frame = h_flex()
            .flex_shrink_0()
            .h(px(28.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(back);
        let id = |what: &str| SharedString::from(format!("{what}-{at}"));
        if let Some(busy) = page.busy {
            return Some(
                frame
                    .child(
                        Button::new(id("act"))
                            .label(busy)
                            .small()
                            .ghost()
                            .h_full()
                            .px_3()
                            .rounded_full()
                            .loading(true)
                            .disabled(true),
                    )
                    .into_any_element(),
            );
        }
        let (&first, rest) = acts.split_first()?;
        let blocked = self.blocked();
        let main = Button::new(id("act"))
            .label(self.label(first))
            .tooltip(blocked.map_or_else(|| self.about(first), str::to_owned))
            .small()
            .ghost()
            .h_full()
            .px_3()
            .rounded_full()
            .disabled(blocked.is_some())
            .on_click(cx.listener(move |this, _, window, cx| this.act(first, window, cx)));
        if rest.is_empty() {
            return Some(frame.child(main).into_any_element());
        }
        let this = cx.entity();
        let rest = rest.to_vec();
        let menu = Popover::new(id("acts"))
            .anchor(match at {
                "panel" => Anchor::TopRight,
                _ if self.at_top(cx) => Anchor::TopLeft,
                _ => Anchor::BottomLeft,
            })
            .open(self.open == Some(Open::Acts(at)))
            .on_open_change(cx.listener(move |this, open: &bool, window, cx| {
                this.set_open(open.then_some(Open::Acts(at)), window, cx)
            }))
            .trigger(
                Button::new(id("other-acts"))
                    .accessibility_label("Other things to do")
                    .small()
                    .ghost()
                    .h(px(26.))
                    .px_2()
                    .rounded_full()
                    // The popover opens on mouse down, which VoiceOver never sends.
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            this.set_open(Some(Open::Acts(at)), window, cx);
                        }
                    }))
                    .child(icon("chevron-down").xsmall().text_color(muted)),
            )
            .content(move |_, _, cx| this.update(cx, |this, cx| this.act_list(&rest, cx)));
        Some(frame.child(main).child(menu).into_any_element())
    }

    /// Whether the message box is at the top of the window, so that lists open downwards.
    fn at_top(&self, _: &Context<Self>) -> bool {
        self.here.as_ref().is_some_and(|here| here.home)
    }

    fn act_list(&self, acts: &[Act], cx: &mut Context<Self>) -> AnyElement {
        let blocked = self.blocked();
        v_flex()
            .min_w(px(180.))
            .children(acts.iter().map(|&act| {
                let label = self.label(act);
                Button::new(SharedString::from(format!("do-{label}")))
                    .accessibility_label(label.clone())
                    .tooltip(blocked.map_or_else(|| self.about(act), str::to_owned))
                    .ghost()
                    .w_full()
                    .h(px(30.))
                    .px_2()
                    .rounded(px(8.))
                    .disabled(blocked.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| this.act(act, window, cx)))
                    .child(div().w_full().text_sm().child(label))
            }))
            .into_any_element()
    }

    /// The branch, and a list to open another one or make one. A worktree keeps its own.
    pub fn branch_button(&self, below: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.page()?.status()?;
        if self.here.as_ref()?.apart {
            return None;
        }
        let mut label = status.branch.clone().unwrap_or("no branch".into());
        if label.chars().count() > 28 {
            label = label.chars().take(27).chain(['…']).collect();
        }
        for (n, sign) in [(status.ahead, '↑'), (status.behind, '↓')] {
            if n > 0 {
                label += &format!("  {sign}{n}");
            }
        }
        let muted = cx.theme().muted_foreground;
        let this = cx.entity();
        Some(
            Popover::new("branches")
                .anchor(match below {
                    true => Anchor::TopLeft,
                    false => Anchor::BottomLeft,
                })
                .open(self.open == Some(Open::Branches))
                .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                    this.set_open(open.then_some(Open::Branches), window, cx)
                }))
                .trigger(
                    Button::new("branch")
                        .accessibility_label(format!("Branch: {label}"))
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, event, window, cx| {
                            if !matches!(event, ClickEvent::Mouse(_)) {
                                this.set_open(Some(Open::Branches), window, cx);
                            }
                        }))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(icon("git-branch").xsmall())
                                .child(label)
                                .child(icon("chevron-down").xsmall().text_color(muted)),
                        ),
                )
                .content(move |_, _, cx| this.update(cx, |this, cx| this.branch_list(cx)))
                .into_any_element(),
        )
    }

    fn branch_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.page().and_then(Page::status) else {
            return div().into_any_element();
        };
        let blocked = self.blocked();
        let typed = self.value(&self.name, cx);
        let look = typed.to_lowercase();
        let line = |id: String, name: &str, icon_name: Option<&str>| {
            Button::new(SharedString::from(id))
                .accessibility_label(name.to_owned())
                .ghost()
                .w_full()
                .h(px(30.))
                .px_2()
                .rounded(px(8.))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .children(icon_name.map(|name| icon(name).small())),
                        )
                        .child(div().min_w_0().truncate().child(name.to_owned())),
                )
        };
        let fits = |name: &&String| name.to_lowercase().contains(&look);
        let here = status.branch.iter().filter(fits).map(|name| {
            line(format!("on-{name}"), name, Some("check"))
                .toggled(true)
                .on_click(cx.listener(|this, _, window, cx| this.set_open(None, window, cx)))
        });
        let here: Vec<_> = here.collect();
        let others: Vec<_> = status
            .others
            .iter()
            .filter(fits)
            .map(|name| {
                let to = name.clone();
                line(format!("to-{name}"), name, None)
                    .disabled(blocked.is_some())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.switch(to.clone(), window, cx)),
                    )
            })
            .collect();
        let known = status.branch.as_ref() == Some(&typed) || status.others.contains(&typed);
        let make = match typed.is_empty() {
            true => "Type a name to create a branch".to_owned(),
            false => format!("Create branch {}", typed.replace(' ', "-")),
        };
        v_flex()
            .w(px(320.))
            .gap_1()
            .child(
                div()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Textarea::new(&self.name).appearance(false)),
            )
            .child(
                v_flex()
                    .id("branch-names")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .children(here)
                    .children(others),
            )
            .when(!known, |d| {
                d.child(
                    line("make-branch".into(), &make, Some("plus"))
                        .disabled(blocked.is_some() || typed.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.new_branch(window, cx))),
                )
            })
            .children(blocked.map(|why| ui::note(why, cx).px_2()))
            .into_any_element()
    }

    /// In the side panel: everything that is not committed, line by line.
    pub fn uncommitted_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((page, status)) = self.page().and_then(|p| Some((p, p.status()?))) else {
            return div().into_any_element();
        };
        let border = cx.theme().border;
        let taken = self.taken().len();
        let (_, added, removed) = self.totals().unwrap_or_default();
        let act = self.act_button("panel", cx);
        // One file, or a few small ones, can show at once.
        let few = page.lines.iter().map(|(_, d)| d.lines.len()).sum::<usize>() < LINES;
        let files: Vec<_> = status
            .files
            .iter()
            .zip(&page.lines)
            .enumerate()
            .map(|(at, (file, (change, lines)))| {
                let open = page.unfolded.get(&file.path).copied();
                // Passwords do not show without being asked for.
                let open = open.unwrap_or(few && !file.may_be_secret());
                self.file(at, file, change, lines, open, page.takes(file), cx)
            })
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .min_h(px(44.))
                    .text_sm()
                    .child(format!("{taken} of {}", count(status.files.len(), "file")))
                    .child(counts(added, removed, cx))
                    .child(div().flex_1())
                    .children(act),
            )
            .when(!status.files.is_empty(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px_4()
                        .pb_3()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            div()
                                .px_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(border)
                                .child(Textarea::new(&self.message).appearance(false)),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("uncommitted")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(status.files.is_empty(), |d| {
                        d.child(ui::note("Everything is committed.", cx).p_4())
                    })
                    .children(files),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn file(
        &self,
        at: usize,
        file: &File,
        change: &Change,
        lines: &FileDiff,
        open: bool,
        taken: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let folder = file.path.strip_suffix(name(&file.path)).unwrap_or_default();
        let word = match (file.may_be_secret() && !taken, lines.new, lines.deleted) {
            (true, ..) => Some("may hold secrets"),
            (_, true, _) => Some("new"),
            (_, _, true) => Some("removed"),
            _ => None,
        };
        let (tick, fold) = (file.path.clone(), file.path.clone());
        let head = Button::new(("uncommitted", at))
            .accessibility_label(format!(
                "{}, {} added, {} removed",
                file.path, change.added, change.removed
            ))
            .tooltip(file.path.clone())
            .ghost()
            .w_full()
            .h(px(36.))
            .px_2()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.page_mut() {
                    page.unfolded.insert(fold.clone(), !open);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .child(
                        icon(if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        })
                        .xsmall()
                        .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::MEDIUM)
                            .when(!taken, |d| d.text_color(muted))
                            .child(name(&file.path).to_owned()),
                    )
                    .child(
                        ui::note(folder.trim_end_matches('/').to_owned(), cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .children(word.map(|word| ui::note(word, cx).flex_shrink_0()))
                    .child(counts(change.added, change.removed, cx).text_xs()),
            );
        let body = open.then(|| {
            if lines.lines.is_empty() {
                return ui::note("Not text, very long, or empty.", cx)
                    .px_4()
                    .pb_3()
                    .into_any_element();
            }
            let rows = lines.lines.iter().take(LINES).enumerate();
            let rows = rows.map(|(row, (kind, number, text))| match kind {
                Line::Gap => gap(cx).into_any_element(),
                _ => code_line(row, *kind, *number, text, cx).into_any_element(),
            });
            code_box(
                ("uncommitted-lines", at),
                rows.collect(),
                lines.lines.len(),
                cx,
            )
        });
        v_flex()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .w_full()
                    .pl_4()
                    .child(
                        Checkbox::new(("take", at))
                            .accessibility_label(format!("Commit {}", file.path))
                            .checked(taken)
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                if let Some(page) = this.page_mut() {
                                    page.ticked.insert(tick.clone(), *on);
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(head)),
            )
            .children(body)
            .into_any_element()
    }

    /// In the side panel: the pull request of this branch.
    pub fn request_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let known = self.page().and_then(|page| {
            let info = page.info.as_ref()?.as_ref().ok()?;
            Some((page, page.status()?, info, info.request.as_ref()?))
        });
        let Some((page, status, info, request)) = known else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (good, bad, muted, border) = (
            theme.success,
            theme.danger,
            theme.muted_foreground,
            theme.border,
        );
        let base = request.base.clone();
        let url = request.url.clone();
        let (word, color) = ui::request_state(request, cx);
        let mut lines: Vec<(String, gpui::Hsla)> = vec![];
        for (n, word, color) in [
            (request.failed, "failed", bad),
            (request.running, "running", muted),
            (request.passed, "passed", good),
        ] {
            if n > 0 {
                lines.push((format!("{} {word}", count(n, "check")), color));
            }
        }
        if !request.merged && request.clashes.is_none() {
            lines.push(("GitHub is still checking if it can be merged".into(), muted));
        }
        let why = if request.draft {
            Some("It is a draft. Mark it as ready on GitHub first")
        } else if request.clashes == Some(true) {
            Some("It clashes with the branch it goes to")
        } else if status.ahead > 0 {
            Some("Push your commits first, or they would be left out")
        } else if request.blocked {
            Some("The repository's rules do not allow it yet")
        } else if info.ways.is_empty() {
            Some("You cannot merge in this repository")
        } else {
            page.busy.map(|_| "One moment")
        };
        let first = info.ways.first().copied();
        let confirm = match self.open {
            Some(Open::Merge(way)) if why.is_none() && !request.merged => {
                let ways: Vec<_> = info
                    .ways
                    .iter()
                    .map(|&other| {
                        ui::tab(other.label(), other == way)
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_open(Some(Open::Merge(other)), window, cx)
                            }))
                    })
                    .collect();
                let warning = match (request.failed, request.running) {
                    (0, 0) => String::new(),
                    (0, n) => format!(" {} still running.", count(n, "check")),
                    (n, _) => format!(" {} failed.", count(n, "check")),
                };
                let text = format!(
                    "This puts #{} into {base} on GitHub, for everyone.{warning}",
                    request.number
                );
                let request = request.clone();
                Some(
                    v_flex()
                        .p_3()
                        .gap_2()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(border)
                        .child(ui::note(text, cx))
                        .child(h_flex().flex_wrap().gap_1().children(ways))
                        .child(
                            h_flex()
                                .gap_1()
                                .justify_end()
                                .child(
                                    Button::new("merge-cancel")
                                        .label("Cancel")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_open(None, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("merge-now")
                                        .label(format!("Merge into {base}"))
                                        .small()
                                        .primary()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.merge(request.clone(), way, window, cx)
                                        })),
                                ),
                        ),
                )
            }
            _ => None,
        };
        let leave = self.acts().contains(&Act::Leave);
        let update = self.acts().contains(&Act::Update);
        let blocked = self.blocked();
        let act = |id: &'static str, act: Act, cx: &mut Context<Self>| {
            Button::new(id)
                .label(self.label(act))
                .tooltip(blocked.map_or_else(|| self.about(act), str::to_owned))
                .small()
                .disabled(blocked.is_some())
                .on_click(cx.listener(move |this, _, window, cx| this.act(act, window, cx)))
        };
        let branch = status.branch.clone().unwrap_or_default();
        v_flex()
            .id("request")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .px_2()
                            .h(px(24.))
                            .gap_1()
                            .rounded_full()
                            .bg(color.opacity(0.12))
                            .text_color(color)
                            .text_sm()
                            .child(
                                icon(match request.merged {
                                    true => "git-merge",
                                    false => "git-pull-request",
                                })
                                .xsmall(),
                            )
                            .child(word),
                    )
                    .child(ui::note(format!("#{}", request.number), cx).text_sm())
                    .child(div().flex_1())
                    .child(
                        ui::icon_button("look-again", "refresh-cw", "Look again")
                            .small()
                            .loading(page.asking)
                            .on_click(cx.listener(|this, _, _, cx| this.read_all(cx))),
                    )
                    .child(
                        ui::icon_button("see-request", "external-link", "See it on GitHub")
                            .small()
                            .on_click(move |_, _, cx| {
                                if url.starts_with("https://") {
                                    cx.open_url(&url);
                                }
                            }),
                    )
                    .when(!request.merged, |d| {
                        d.child(
                            Button::new("merge")
                                .label("Merge")
                                .small()
                                .primary()
                                .disabled(why.is_some())
                                .when_some(why, |b, why| b.tooltip(why))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let open = first.map(Open::Merge);
                                    let shown = matches!(this.open, Some(Open::Merge(_)));
                                    this.set_open(open.filter(|_| !shown), window, cx);
                                })),
                        )
                    })
                    .when(leave, |d| d.child(act("leave", Act::Leave, cx).primary())),
            )
            .children(confirm)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(request.title.clone()),
            )
            .child(ui::note(format!("{branch} → {base}"), cx))
            .children(why.filter(|_| !request.merged).map(|why| ui::note(why, cx)))
            .when(!lines.is_empty(), |d| {
                d.child(
                    h_flex().flex_wrap().gap_3().text_sm().children(
                        lines
                            .into_iter()
                            .map(|(text, color)| div().text_color(color).child(text)),
                    ),
                )
            })
            .when(update, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .child(
                            ui::note(
                                format!(
                                    "{base} has {} that this branch lacks.",
                                    count(status.under_base, "commit")
                                ),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(act("update", Act::Update, cx).ghost()),
                )
            })
            .when(!request.text.is_empty(), |d| {
                d.child(
                    div().pt_3().border_t_1().border_color(border).child(
                        TextView::markdown(
                            ("request-text", request.number as usize),
                            request.text.clone(),
                        )
                        .selectable(true),
                    ),
                )
            })
            .into_any_element()
    }
}

/// What git knows about a folder, with the lines that are not committed.
#[allow(clippy::type_complexity)]
fn look_at(folder: &Path) -> (Result<Option<Status>, String>, Vec<(Change, FileDiff)>) {
    let status = github::status(folder);
    let files = match &status {
        Ok(Some(status)) => status.files.as_slice(),
        _ => &[],
    };
    let lines = github::uncommitted(folder, files);
    (status, lines)
}

/// The person's message, or one that Claude writes.
fn written(folder: &Path, files: &[File], message: String) -> Result<String, String> {
    if !message.is_empty() {
        return Ok(message);
    }
    github::suggest_message(folder, files).map_err(|why| {
        format!("Claude could not write a message, so nothing was committed. Write one under Changes. {why}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(branch: &str) -> Status {
        Status {
            branch: Some(branch.into()),
            remote: Some("origin".into()),
            published: true,
            base: Some("main".into()),
            ..Status::default()
        }
    }

    fn list(status: &Status, takes: usize) -> Vec<Act> {
        acts(status, None, "main", takes)
    }

    #[test]
    fn the_first_action_is_what_comes_next() {
        let mut status = on("idea");
        assert_eq!(list(&status, 0), []);
        assert_eq!(list(&status, 2), [Act::CommitPush, Act::Commit]);
        status.ahead = 1;
        assert_eq!(list(&status, 0), [Act::Push]);
        // A push would be refused, so the new commits come first.
        status.behind = 1;
        assert_eq!(list(&status, 0), [Act::Pull]);
        assert_eq!(list(&status, 1), [Act::Commit, Act::Pull]);
        status.unfinished = true;
        assert_eq!(list(&status, 1), []);
    }

    #[test]
    fn a_project_without_a_remote_only_commits() {
        let status = Status {
            remote: None,
            ..on("main")
        };
        assert_eq!(list(&status, 1), [Act::Commit]);
    }
}
