//! Draws a flow, and where the current run is in it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, Bounds, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, Styled, Window,
    canvas, div, fill, point, prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, h_flex};
use motto_core::agents::AgentKind;
use motto_core::flow::{END, Edge, EdgeKind, Flow, Step};
use motto_core::layout::{HEADER_HEIGHT, Layout, PlacedEdge, ROW_HEIGHT, Rect, layout};

use crate::models::Models;
use crate::ui::agent_color;

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Running,
    Waiting,
    Done,
    Failed,
    /// Cut short because the person stopped the run.
    Stopped,
}

/// What a run has touched so far.
#[derive(Default)]
pub struct Trail {
    pub steps: HashMap<String, State>,
    pub taken: HashSet<Edge>,
}

/// Called with the step that was clicked.
pub type Pick = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// The diagram small enough for a card: its shape and its agents, without words.
pub fn thumbnail(flow: &Flow, cx: &App) -> impl IntoElement + use<> {
    let layout = layout(flow);
    let theme = cx.theme();
    let line = theme.muted_foreground.opacity(0.5);
    let nodes: Vec<(Rect, Hsla)> = layout
        .nodes
        .iter()
        .map(|(id, rect)| {
            let color = match flow.steps.get(id) {
                Some(Step::Agent(s)) => agent_color(s.agent),
                Some(Step::Manager(s)) => agent_color(s.agent),
                Some(Step::Choice(_) | Step::Approval(_)) => theme.magenta,
                Some(Step::Parallel(_)) => theme.muted_foreground,
                None => theme.border,
            };
            (*rect, color)
        })
        .collect();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let scale = (w / layout.width).min(h / layout.height).min(0.6);
            let left = (w - layout.width * scale) / 2.;
            let top = (h - layout.height * scale) / 2.;
            let at = |(x, y): (f32, f32)| {
                bounds.origin + point(px(left + x * scale), px(top + y * scale))
            };
            for edge in &layout.edges {
                let mut path = PathBuilder::stroke(px(1.));
                path.move_to(at(edge.points[0]));
                for to in &edge.points[1..] {
                    path.line_to(at(*to));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, line);
                }
            }
            for (rect, color) in &nodes {
                let bounds = Bounds::from_corners(
                    at((rect.x, rect.y)),
                    at((rect.x + rect.w, rect.y + rect.h)),
                );
                // Softer than in the diagram itself, because here whole blocks have the color.
                window.paint_quad(fill(bounds, color.opacity(0.7)).corner_radii(px(3.)));
            }
        },
    )
    .size_full()
}

pub fn diagram(
    flow: &Flow,
    trail: &Trail,
    picked: Option<&str>,
    models: &Models,
    pick: Pick,
    cx: &App,
) -> impl IntoElement + use<> {
    draw(flow, layout(flow), trail, picked, models, Some(pick), cx)
}

/// The diagram placed as `layout` says. With `pick`, pressing an agent calls it. Without, the
/// steps do not react, and whoever draws them handles the mouse.
pub fn draw(
    flow: &Flow,
    layout: Layout,
    trail: &Trail,
    picked: Option<&str>,
    models: &Models,
    pick: Option<Pick>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (idle, active) = (theme.muted_foreground.opacity(0.45), theme.primary);
    let labels: Vec<_> = layout
        .edges
        .iter()
        .filter_map(|placed| {
            let text = match placed.edge.kind {
                EdgeKind::If(i) => (i + 1).to_string(),
                EdgeKind::Else => "else".into(),
                EdgeKind::Error => "error".into(),
                EdgeKind::Reject => "no".into(),
                EdgeKind::Next
                    if matches!(flow.steps.get(&placed.edge.from), Some(Step::Approval(_))) =>
                {
                    "yes".into()
                }
                _ => return None,
            };
            let (x, y) = placed.points[0];
            // One that leaves from the side has its name there, any other below.
            let (x, y) = if placed.back && placed.points[1].1 == y {
                (x + 4., y - 9.)
            } else {
                (x - 9., y + 5.)
            };
            Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .px_1()
                    .rounded(px(4.))
                    .bg(theme.background)
                    .text_xs()
                    .text_color(if trail.taken.contains(&placed.edge) {
                        active
                    } else {
                        theme.muted_foreground
                    })
                    .child(text),
            )
        })
        .collect();
    // Taken edges go last so they sit on top.
    let mut edges: Vec<(PlacedEdge, bool)> = layout
        .edges
        .into_iter()
        .map(|e| {
            let taken = trail.taken.contains(&e.edge);
            (e, taken)
        })
        .collect();
    edges.sort_by_key(|(_, taken)| *taken);

    div()
        .relative()
        .flex_shrink_0()
        .w(px(layout.width))
        .h(px(layout.height))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (edge, taken) in &edges {
                        paint_edge(
                            edge,
                            bounds,
                            if *taken { active } else { idle },
                            *taken,
                            window,
                        );
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .children(layout.nodes.iter().map(|(id, rect)| {
            let look = Look {
                state: trail.steps.get(id).copied(),
                picked: picked == Some(id),
            };
            node(flow, id, *rect, look, models, pick.as_ref(), cx)
        }))
        .children(labels)
}

fn paint_edge(
    edge: &PlacedEdge,
    bounds: Bounds<Pixels>,
    color: Hsla,
    taken: bool,
    window: &mut gpui::Window,
) {
    let at = |(x, y): (f32, f32)| bounds.origin + point(px(x), px(y));
    let mut line = PathBuilder::stroke(px(if taken { 2.5 } else { 1.5 }));
    if matches!(edge.edge.kind, EdgeKind::Error | EdgeKind::Reject) && !taken {
        line = line.dash_array(&[px(5.), px(4.)]);
    }
    line.move_to(at(edge.points[0]));
    for pair in edge.points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if edge.back {
            line.line_to(at((x1, y1)));
        } else {
            let bend = edge.bend((x0, y0), (x1, y1));
            line.cubic_bezier_to(at((x1, y1)), at((x0, y0 + bend)), at((x1, y1 - bend)));
        }
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
    let tip = edge.points[edge.points.len() - 1];
    let (a, b) = ((tip.0 - 4.5, tip.1 - 8.), (tip.0 + 4.5, tip.1 - 8.));
    let corners: [Point<Pixels>; 3] = [at(tip), at(a), at(b)];
    let mut head = PathBuilder::fill();
    head.add_polygon(&corners, true);
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

struct Look {
    state: Option<State>,
    picked: bool,
}

/// The second line of an agent: its model, or its own name when that is left to it.
fn runs_on(agent: AgentKind, model: Option<&str>, models: &Models) -> String {
    model.map_or_else(
        || agent.label().to_owned(),
        |model| models.name(agent, model),
    )
}

fn node(
    flow: &Flow,
    id: &str,
    rect: Rect,
    Look { state, picked }: Look,
    models: &Models,
    pick: Option<&Pick>,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let border = match state {
        Some(State::Running) => theme.primary,
        Some(State::Waiting) => theme.warning,
        Some(State::Done) => theme.success,
        Some(State::Failed) => theme.danger,
        Some(State::Stopped) => theme.muted_foreground,
        None if picked => theme.primary,
        None => theme.border,
    };
    let base = div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .bg(theme.popover)
        .border_color(border)
        .when_else(
            state.is_some() || picked,
            |d| d.border_2(),
            |d| d.border_1(),
        );
    if id == END {
        return base
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("End");
    }
    let (color, detail) = match &flow.steps[id] {
        Step::Agent(s) => (
            agent_color(s.agent),
            format!(
                "{} · {}",
                runs_on(s.agent, s.model.as_deref(), models),
                s.access.label().to_lowercase()
            ),
        ),
        Step::Manager(s) => (
            agent_color(s.agent),
            format!(
                "{} manages {}",
                runs_on(s.agent, s.model.as_deref(), models),
                s.workers.len()
            ),
        ),
        Step::Choice(_) => (theme.magenta, "First true condition wins".into()),
        Step::Parallel(s) => (
            theme.muted_foreground,
            format!("{} at the same time", s.branches.len()),
        ),
        Step::Approval(_) => (theme.magenta, "Waits for you".into()),
    };
    let status = match state {
        Some(State::Running) => "running",
        Some(State::Waiting) => "waiting",
        Some(State::Done) => "done",
        Some(State::Failed) => "failed",
        Some(State::Stopped) => "stopped",
        None => "",
    };
    let row = |label: String, text: String| {
        h_flex()
            .h(px(ROW_HEIGHT))
            .px_3()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme.muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .child(text),
            )
    };
    let has_agent = matches!(&flow.steps[id], Step::Agent(_) | Step::Manager(_));
    let step = id.to_owned();
    base.rounded(px(8.))
        .overflow_hidden()
        // Behind the words, so its hover color does not cover them.
        .when_some(pick.filter(|_| has_agent).cloned(), |d, pick| {
            d.child(
                Button::new(gpui::SharedString::from(format!("node-{id}")))
                    .ghost()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .accessibility_label(format!("Pick the model of {id}"))
                    .on_click(move |_, window, cx| pick(&step, window, cx)),
            )
        })
        .child(
            h_flex()
                .h(px(HEADER_HEIGHT - 2.))
                .px_3()
                .gap_3()
                .child(div().flex_shrink_0().size(px(10.)).rounded_full().bg(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(id.to_owned()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(border)
                        .child(status),
                ),
        )
        .when_some(
            match &flow.steps[id] {
                Step::Choice(s) => Some(s),
                _ => None,
            },
            |d, s| {
                d.children(
                    s.when
                        .iter()
                        .enumerate()
                        .map(|(i, w)| row((i + 1).to_string(), w.condition.clone())),
                )
                .child(row("else".into(), format!("→ {}", s.default)))
            },
        )
}
