//! The tabs of the window: what each one shows, in which order, and how they come back after a
//! restart.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many closed tabs can be brought back.
const CLOSED: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum View {
    /// The project's main page.
    Home,
    /// An empty conversation.
    New,
    /// A chat, by its id.
    Chat(String),
    /// The project's shared context.
    Context,
    /// All diagrams.
    Diagrams,
    /// One diagram. The library has it, unless it is the project's `own`.
    Diagram {
        name: String,
        own: bool,
    },
    Worktrees,
    Settings,
}

/// What a tab shows, and which project is open next to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub folder: Option<PathBuf>,
    pub view: View,
}

impl Page {
    pub fn new(folder: Option<PathBuf>, view: View) -> Self {
        Self { folder, view }
    }

    /// Whether it is about a project, and makes no sense without it.
    fn needs_project(&self) -> bool {
        match self.view {
            View::Home | View::New | View::Chat(_) | View::Context => true,
            View::Diagram { own, .. } => own,
            View::Diagrams | View::Worktrees | View::Settings => false,
        }
    }

    /// Whether both show the same thing, so that one tab is enough for them.
    pub fn same(&self, other: &Self) -> bool {
        self.view == other.view && (!self.needs_project() || self.folder == other.folder)
    }

    fn is_chat(&self, folder: &Path, id: &str) -> bool {
        self.folder.as_deref() == Some(folder) && matches!(&self.view, View::Chat(is) if is == id)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// Tells the tabs apart while the app runs.
    #[serde(skip)]
    pub key: u64,
    pub page: Page,
    /// The name of its chat or diagram, for when that is not known yet.
    #[serde(default)]
    pub title: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    active: usize,
    tabs: Vec<Tab>,
}

#[derive(Default)]
pub struct Tabs {
    file: Option<PathBuf>,
    list: Vec<Tab>,
    /// The place of the tab on screen. Only without meaning when there are no tabs.
    active: usize,
    /// The ones that were closed and where they were, the last one at the end.
    closed: Vec<(usize, Tab)>,
    keys: u64,
}

impl Tabs {
    /// The tabs from last time. Projects that are not in `folders` any more take theirs along.
    pub fn load(file: PathBuf, folders: &[PathBuf]) -> Self {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let saved: Saved = serde_json::from_str(&text).unwrap_or_default();
        let mut tabs = Self {
            file: Some(file),
            active: saved.active,
            ..Self::default()
        };
        for tab in saved.tabs {
            let key = tabs.key();
            tabs.list.push(Tab { key, ..tab });
        }
        let listed = |folder: &PathBuf| folders.contains(folder);
        let gone: Vec<_> = tabs
            .list
            .iter()
            .filter_map(|tab| tab.page.folder.clone())
            .filter(|folder| !listed(folder))
            .collect();
        for folder in gone {
            tabs.drop_project(&folder);
        }
        tabs.active = tabs.active.min(tabs.list.len().saturating_sub(1));
        tabs
    }

    /// At worst the tabs are not there after a restart, so nobody is bothered with a problem.
    fn save(&self) {
        let Some(file) = &self.file else { return };
        let saved = Saved {
            active: self.active,
            tabs: self.list.clone(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&saved) {
            let _ = fs::write(file, text);
        }
    }

    fn key(&mut self) -> u64 {
        self.keys += 1;
        self.keys
    }

    pub fn list(&self) -> &[Tab] {
        &self.list
    }

    pub fn active(&self) -> Option<&Tab> {
        self.list.get(self.active)
    }

    pub fn place(&self, key: u64) -> Option<usize> {
        self.list.iter().position(|tab| tab.key == key)
    }

    fn showing(&self, page: &Page) -> Option<usize> {
        // The one on screen first, so nothing moves when it already shows the page.
        let on_screen = self.active().filter(|tab| tab.page.same(page));
        match on_screen {
            Some(_) => Some(self.active),
            None => self.list.iter().position(|tab| tab.page.same(page)),
        }
    }

    /// Goes to the tab that has the page. When none has it, the tab on screen shows it, or a
    /// new one next to it if it should stay `apart`.
    pub fn visit(&mut self, page: Page, title: Option<String>, apart: bool) {
        match self.showing(&page) {
            Some(at) => {
                self.active = at;
                self.list[at].page = page;
            }
            None if apart || self.list.is_empty() => {
                let tab = Tab {
                    key: self.key(),
                    page,
                    title: String::new(),
                };
                let at = (self.active + 1).min(self.list.len());
                self.list.insert(at, tab);
                self.active = at;
            }
            None => {
                let tab = &mut self.list[self.active];
                tab.page = page;
                tab.title = String::new();
            }
        }
        if let Some(title) = title {
            self.list[self.active].title = title;
        }
        self.save();
    }

    /// Notes that the screen shows something else now, without anybody asking for a tab. `gone`
    /// says that what it showed before is not there any more. Returns whether anything changed.
    pub fn follow(&mut self, page: Page, gone: bool) -> bool {
        let Some(tab) = self.active() else {
            return false;
        };
        if tab.page == page {
            return false;
        }
        let before = tab.key;
        self.visit(page, None, false);
        if gone && self.active().is_some_and(|tab| tab.key != before) {
            self.take(before);
            self.save();
        }
        true
    }

    /// Goes to the tab with this key.
    pub fn select(&mut self, key: u64) -> bool {
        let Some(at) = self.place(key) else {
            return false;
        };
        self.active = at;
        self.save();
        true
    }

    /// The tab `by` places further, going around at the ends.
    pub fn next(&self, by: isize) -> Option<u64> {
        let count = self.list.len() as isize;
        let at = (self.active as isize + by).checked_rem_euclid(count)?;
        Some(self.list[at as usize].key)
    }

    /// Takes a tab out. The one after it moves up when it was on screen, or the one before it.
    fn take(&mut self, key: u64) -> Option<(usize, Tab)> {
        let at = self.place(key)?;
        let tab = self.list.remove(at);
        if at < self.active || self.active == self.list.len() {
            self.active = self.active.saturating_sub(1);
        }
        Some((at, tab))
    }

    /// Closes a tab, which can be brought back.
    pub fn close(&mut self, key: u64) {
        if let Some(closed) = self.take(key) {
            self.closed.push(closed);
            if self.closed.len() > CLOSED {
                self.closed.remove(0);
            }
            self.save();
        }
    }

    /// Whether `reopen` has something to bring back.
    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    /// The tab that was closed last, at its old place. Returns its page.
    pub fn reopen(&mut self) -> Option<Page> {
        let (at, tab) = self.closed.pop()?;
        let page = tab.page.clone();
        match self.showing(&page) {
            Some(at) => self.active = at,
            None => {
                let at = at.min(self.list.len());
                self.list.insert(at, tab);
                self.active = at;
            }
        }
        self.save();
        Some(page)
    }

    /// Puts a tab at the place of another one.
    pub fn move_to(&mut self, key: u64, other: u64) {
        let (Some(from), Some(to)) = (self.place(key), self.place(other)) else {
            return;
        };
        let active = self.active().map(|tab| tab.key);
        let tab = self.list.remove(from);
        self.list.insert(to, tab);
        if let Some(at) = active.and_then(|key| self.place(key)) {
            self.active = at;
        }
        self.save();
    }

    /// Notes what a chat or diagram is called.
    pub fn name(&mut self, key: u64, title: String) {
        if let Some(at) = self.place(key)
            && self.list[at].title != title
        {
            self.list[at].title = title;
            self.save();
        }
    }

    /// Lets go of a chat that is not in the project's list any more. A tab on screen goes to
    /// the project's main page, as the screen does. Returns whether another tab had that.
    pub fn drop_chat(&mut self, folder: &Path, id: &str) -> bool {
        self.closed.retain(|(_, tab)| !tab.page.is_chat(folder, id));
        let tab = self.list.iter().find(|tab| tab.page.is_chat(folder, id));
        let Some(key) = tab.map(|tab| tab.key) else {
            return false;
        };
        if self.active().is_some_and(|tab| tab.key == key) {
            self.follow(Page::new(Some(folder.into()), View::Home), true);
            return self.place(key).is_none();
        }
        self.take(key);
        self.save();
        false
    }

    /// Lets go of a project. Tabs that do without one stay.
    pub fn drop_project(&mut self, folder: &Path) {
        let of = |page: &Page| page.folder.as_deref() == Some(folder);
        self.closed
            .retain(|(_, tab)| !(of(&tab.page) && tab.page.needs_project()));
        let gone: Vec<_> = self
            .list
            .iter()
            .filter(|tab| of(&tab.page) && tab.page.needs_project())
            .map(|tab| tab.key)
            .collect();
        for key in gone {
            self.take(key);
        }
        let closed = self.closed.iter_mut().map(|(_, tab)| tab);
        for tab in self.list.iter_mut().chain(closed) {
            if of(&tab.page) {
                tab.page.folder = None;
            }
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::temporary;

    fn page(folder: &str, view: View) -> Page {
        Page::new(Some(folder.into()), view)
    }

    fn chat(folder: &str, id: &str) -> Page {
        page(folder, View::Chat(id.into()))
    }

    /// The tabs in a short form, with the one on screen in brackets.
    fn shown(tabs: &Tabs) -> String {
        let name = |tab: &Tab| match &tab.page.view {
            View::Chat(id) => id.clone(),
            View::Diagram { name, .. } => name.clone(),
            other => format!("{other:?}").to_lowercase(),
        };
        let names = tabs.list.iter().enumerate().map(|(at, tab)| {
            if at == tabs.active {
                format!("[{}]", name(tab))
            } else {
                name(tab)
            }
        });
        names.collect::<Vec<_>>().join(" ")
    }

    fn some(ids: &[&str]) -> Tabs {
        let mut tabs = Tabs::default();
        for id in ids {
            tabs.visit(chat("/shop", id), None, true);
        }
        tabs
    }

    fn key(tabs: &Tabs, at: usize) -> u64 {
        tabs.list[at].key
    }

    #[test]
    fn a_page_opens_in_the_tab_on_screen_or_apart() {
        let mut tabs = Tabs::default();
        tabs.visit(page("/shop", View::Home), None, false);
        tabs.visit(chat("/shop", "a"), Some("Add a tip".into()), false);
        assert_eq!(shown(&tabs), "[a]");
        assert_eq!(tabs.active().unwrap().title, "Add a tip");
        tabs.visit(chat("/shop", "b"), None, true);
        assert_eq!(shown(&tabs), "a [b]");
        // Another page has another name.
        tabs.visit(page("/shop", View::Diagrams), None, false);
        assert_eq!(shown(&tabs), "a [diagrams]");
        assert_eq!(tabs.active().unwrap().title, "");
    }

    #[test]
    fn nothing_is_open_twice() {
        let mut tabs = some(&["a", "b", "c"]);
        tabs.visit(chat("/shop", "a"), None, false);
        assert_eq!(shown(&tabs), "[a] b c");
        tabs.visit(chat("/shop", "c"), None, true);
        assert_eq!(shown(&tabs), "a b [c]");
        // The same id in another project is another chat.
        tabs.visit(chat("/blog", "a"), None, true);
        assert_eq!(shown(&tabs), "a b c [a]");
        // There is one Worktrees page, whichever project is open next to it.
        tabs.visit(page("/shop", View::Worktrees), None, true);
        tabs.visit(chat("/shop", "b"), None, false);
        tabs.visit(page("/blog", View::Worktrees), None, true);
        assert_eq!(shown(&tabs), "a b c a [worktrees]");
        let folder = tabs.active().unwrap().page.folder.clone();
        assert_eq!(folder, Some("/blog".into()));
    }

    #[test]
    fn a_new_tab_goes_next_to_the_one_on_screen() {
        let mut tabs = some(&["a", "b", "c"]);
        tabs.select(key(&tabs, 0));
        tabs.visit(page("/shop", View::New), None, true);
        assert_eq!(shown(&tabs), "a [new] b c");
    }

    #[test]
    fn closing_goes_to_the_next_one() {
        let mut tabs = some(&["a", "b", "c", "d"]);
        tabs.select(key(&tabs, 1));
        tabs.close(key(&tabs, 1));
        assert_eq!(shown(&tabs), "a [c] d");
        tabs.close(key(&tabs, 0));
        assert_eq!(shown(&tabs), "[c] d");
        tabs.select(key(&tabs, 1));
        tabs.close(key(&tabs, 1));
        assert_eq!(shown(&tabs), "[c]");
        tabs.close(key(&tabs, 0));
        assert!(tabs.active().is_none());
        assert_eq!(tabs.next(1), None);
    }

    #[test]
    fn closed_tabs_come_back_to_their_place() {
        let mut tabs = some(&["a", "b", "c"]);
        tabs.close(key(&tabs, 1));
        tabs.close(key(&tabs, 0));
        assert_eq!(shown(&tabs), "[c]");
        assert_eq!(tabs.reopen(), Some(chat("/shop", "a")));
        assert_eq!(shown(&tabs), "[a] c");
        // It was opened by hand in the meantime.
        tabs.visit(chat("/shop", "b"), None, false);
        assert_eq!(shown(&tabs), "[b] c");
        tabs.select(key(&tabs, 1));
        assert_eq!(tabs.reopen(), Some(chat("/shop", "b")));
        assert_eq!(shown(&tabs), "[b] c");
        assert!(!tabs.can_reopen());
    }

    #[test]
    fn going_through_the_tabs_goes_around() {
        let mut tabs = some(&["a", "b", "c"]);
        assert_eq!(tabs.next(1), Some(key(&tabs, 0)));
        tabs.select(key(&tabs, 0));
        assert_eq!(tabs.next(-1), Some(key(&tabs, 2)));
    }

    #[test]
    fn moving_a_tab_keeps_the_one_on_screen() {
        let mut tabs = some(&["a", "b", "c"]);
        tabs.move_to(key(&tabs, 0), key(&tabs, 2));
        assert_eq!(shown(&tabs), "b [c] a");
        tabs.move_to(key(&tabs, 1), key(&tabs, 0));
        assert_eq!(shown(&tabs), "[c] b a");
    }

    #[test]
    fn a_tab_follows_the_screen() {
        // An empty conversation becomes a chat when something is sent.
        let mut tabs = some(&["a", "b"]);
        tabs.visit(page("/shop", View::New), None, true);
        assert!(tabs.follow(chat("/shop", "c"), false));
        assert!(!tabs.follow(chat("/shop", "c"), false));
        assert_eq!(shown(&tabs), "a b [c]");
        // Another tab has it already, so this one stays as it is.
        tabs.follow(chat("/shop", "a"), false);
        assert_eq!(shown(&tabs), "[a] b c");
        // Unless there is nothing left to show in it.
        tabs.follow(chat("/shop", "b"), true);
        assert_eq!(shown(&tabs), "[b] c");
    }

    #[test]
    fn a_chat_that_goes_takes_its_tab_along() {
        let mut tabs = some(&["a", "b", "c"]);
        tabs.close(key(&tabs, 0));
        tabs.drop_chat(Path::new("/shop"), "a");
        assert!(!tabs.can_reopen());
        tabs.drop_chat(Path::new("/blog"), "b");
        assert_eq!(shown(&tabs), "b [c]");
        tabs.drop_chat(Path::new("/shop"), "b");
        assert_eq!(shown(&tabs), "[c]");
        // The screen shows the main page instead.
        assert!(!tabs.drop_chat(Path::new("/shop"), "c"));
        assert_eq!(shown(&tabs), "[home]");
        tabs.visit(chat("/shop", "d"), None, true);
        assert!(tabs.drop_chat(Path::new("/shop"), "d"));
        assert_eq!(shown(&tabs), "[home]");
    }

    #[test]
    fn a_project_that_goes_leaves_what_does_without_it() {
        let own = View::Diagram {
            name: "own".into(),
            own: true,
        };
        let shared = View::Diagram {
            name: "shared".into(),
            own: false,
        };
        let mut tabs = some(&["a"]);
        tabs.visit(chat("/blog", "b"), None, true);
        for view in [own, shared, View::Settings] {
            tabs.visit(page("/shop", view), None, true);
        }
        tabs.drop_project(Path::new("/shop"));
        assert_eq!(shown(&tabs), "b shared [settings]");
        assert_eq!(tabs.active().unwrap().page.folder, None);
    }

    #[test]
    fn tabs_come_back_after_a_restart() {
        let dir = temporary("tabs").folder;
        let file = dir.join("tabs.json");
        let folders = [PathBuf::from("/shop"), "/blog".into()];
        let mut tabs = Tabs::load(file.clone(), &folders);
        assert!(tabs.active().is_none());
        for id in ["a", "b", "c"] {
            tabs.visit(chat("/shop", id), Some(id.to_uppercase()), true);
        }
        tabs.visit(chat("/blog", "d"), None, true);
        tabs.select(key(&tabs, 1));

        let again = Tabs::load(file.clone(), &folders);
        assert_eq!(shown(&again), "a [b] c d");
        assert_eq!(again.active().unwrap().title, "B");
        let keys: std::collections::HashSet<_> = again.list.iter().map(|tab| tab.key).collect();
        assert_eq!(keys.len(), 4);

        // A project was taken off the list, and then the file was damaged.
        let again = Tabs::load(file.clone(), &folders[1..]);
        assert_eq!(shown(&again), "[d]");
        fs::write(&file, "{ not json").unwrap();
        assert!(Tabs::load(file, &folders).active().is_none());
    }
}
