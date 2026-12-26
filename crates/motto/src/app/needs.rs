//! "Needs you": the chats of every project that wait for the person or ended unseen, in the
//! sidebar and as notifications of the system.

use std::path::{Path, PathBuf};

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, SystemNotification, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};

use super::tabs::apart;
use super::{Motto, Screen};
use crate::flows::{Need, Why};
use crate::ui;

/// How many rows show before the list scrolls.
const ROWS: f32 = 5.;

/// Names a chat for the system, which hands it back when its notification is pressed. That can
/// be after a restart, so it says everything that is needed to open the chat.
fn tag(folder: &Path, id: &str) -> String {
    format!("{id}\n{}", folder.display())
}

fn read_tag(tag: &str) -> Option<(PathBuf, String)> {
    let (id, folder) = tag.split_once('\n')?;
    Some((folder.into(), id.into()))
}

/// Short, and without what the agents said: it can show on a locked screen.
fn notification(project: &str, folder: &Path, need: &Need) -> SystemNotification {
    SystemNotification {
        tag: tag(folder, &need.id).into(),
        title: need.title.clone().into(),
        body: format!("{} · {project}", need.why.label()).into(),
        actions: vec![],
    }
}

impl Motto {
    /// Opens the chat of a notification that is pressed.
    pub(super) fn listen(window: &Window, cx: &mut Context<Self>) {
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        cx.on_system_notification_response(move |response, cx| {
            let Some((folder, id)) = read_tag(&response.tag) else {
                return;
            };
            cx.activate(true);
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                let _ = this.update(cx, |this, cx| {
                    this.open_chat(&folder, id, None, true, window, cx)
                });
            });
        });
    }

    /// Whoever has Motto in front sees the list. Everybody else gets a notification.
    pub(super) fn told(
        &mut self,
        folder: &Path,
        need: &Need,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if window.is_window_active() {
            return;
        }
        let Some(open) = self.find(folder) else {
            return;
        };
        let notification = notification(&open.project.name(), folder, need);
        self.notified.insert(notification.tag.to_string());
        cx.show_system_notification(notification);
    }

    /// The chat on screen, whether or not the window is in front.
    fn on_screen(&self, cx: &Context<Self>) -> Option<(PathBuf, String)> {
        let open = self.current().filter(|_| self.screen == Screen::Flows)?;
        Some((
            open.project.folder.clone(),
            open.flows.read(cx).readable_id()?,
        ))
    }

    /// Takes away what the person has seen or dealt with.
    pub(super) fn see(&mut self, window: &Window, cx: &mut Context<Self>) {
        let reading = self.on_screen(cx).filter(|_| window.is_window_active());
        if let Some((folder, id)) = &reading
            && let Some(open) = self.find(folder)
        {
            open.flows
                .clone()
                .update(cx, |flows, cx| flows.seen(id, cx));
        }
        if self.notified.is_empty() {
            return;
        }
        let read = reading.map(|(folder, id)| tag(&folder, &id));
        let mut current: Vec<_> = self
            .needs(cx)
            .iter()
            .map(|(folder, _, need)| tag(folder, &need.id))
            .collect();
        current.retain(|tag| Some(tag) != read.as_ref());
        self.notified.retain(|tag| {
            let keep = current.contains(tag);
            if !keep {
                cx.dismiss_system_notification(tag).detach();
            }
            keep
        });
    }

    /// Every chat that needs the person, with its project. The ones that wait come first.
    fn needs(&self, cx: &Context<Self>) -> Vec<(PathBuf, String, Need)> {
        let mut needs: Vec<_> = self
            .opened
            .iter()
            .flat_map(|open| {
                let needs = open.flows.read(cx).needs().into_iter();
                needs.map(|need| (open.project.folder.clone(), open.project.name(), need))
            })
            .collect();
        needs.sort_by_key(|(_, _, need)| need.why != Why::Waiting);
        needs
    }

    /// The list in the sidebar. `None` when nothing needs the person.
    pub(super) fn needs_you(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = self.on_screen(cx);
        let mut needs = self.needs(cx);
        needs.retain(|(folder, _, need)| {
            shown
                .as_ref()
                .is_none_or(|(at, id)| at != folder || *id != need.id)
        });
        if needs.is_empty() {
            return None;
        }
        let ended = needs.iter().any(|(_, _, need)| need.why != Why::Waiting);
        let rows: Vec<_> = needs
            .into_iter()
            .map(|(folder, project, need)| need_row(folder, project, need, cx))
            .collect();
        let clear = ended.then(|| {
            ui::icon_button("all-seen", "check-check", "Mark the ended ones as seen")
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    for open in &this.opened {
                        open.flows
                            .clone()
                            .update(cx, |flows, cx| flows.all_seen(cx));
                    }
                    cx.notify();
                }))
        });
        Some(
            v_flex()
                .flex_shrink_0()
                .pb_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .h(px(40.))
                        .pl_4()
                        .pr_3()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Needs you"),
                        )
                        .children(clear),
                )
                .child(
                    v_flex()
                        .id("needs")
                        .max_h(px(ROWS * (ui::ROW_HEIGHT + 2.)))
                        .px_2()
                        .gap(px(2.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }
}

fn need_row(folder: PathBuf, project: String, need: Need, cx: &mut Context<Motto>) -> Button {
    let theme = cx.theme();
    let (icon, color) = match need.why {
        Why::Waiting => ("circle-question-mark", theme.warning),
        Why::Failed => ("circle-x", theme.danger),
        Why::Finished => ("circle-check", theme.success),
        Why::Marked => ("mail", theme.info),
    };
    let about = format!("{} · {project}", need.why.label());
    let (id, title) = (need.id, need.title.clone());
    Button::new(SharedString::from(format!("need-{id}")))
        .accessibility_label(format!("{}, {about}", need.title))
        .tooltip(about)
        .ghost()
        .w_full()
        .h(px(ui::ROW_HEIGHT))
        .flex_shrink_0()
        .px_2()
        .rounded(px(8.))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.))
                .text_size(px(14.))
                .child(
                    Icon::empty()
                        .path(format!("icons/{icon}.svg"))
                        .small()
                        .text_color(color),
                )
                .child(div().flex_1().min_w_0().truncate().child(need.title))
                .child(
                    div()
                        .max_w(px(80.))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(project),
                ),
        )
        .on_click(cx.listener(move |this, event, window, cx| {
            let title = Some(title.clone());
            this.open_chat(&folder, id.clone(), title, apart(event), window, cx)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_leads_back_to_its_chat() {
        let folder = Path::new("/a folder/with\nodd names");
        let read = read_tag(&tag(folder, "20261224-1"));
        assert_eq!(read, Some((folder.into(), "20261224-1".into())));
        assert_eq!(read_tag("something else"), None);
    }

    #[test]
    fn a_notification_says_which_chat_and_why() {
        let need = Need {
            id: "1".into(),
            title: "Add a tip".into(),
            why: Why::Waiting,
        };
        let told = notification("shop", Path::new("/shop"), &need);
        assert_eq!(told.title.as_str(), "Add a tip");
        assert_eq!(told.body.as_str(), "Needs your answer · shop");
    }
}
