//! The Build tab: drag steps onto the canvas, pull lines between them, and change each one.
//!
//! The file is the only truth. Every change goes through `motto_core::builder`, which gives the
//! new text of the file, and the sheet saves it like anything typed in the Edit tab.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PathBuilder, Pixels, Point, ScrollEvent, SharedString, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use motto_core::agents::Access;
use motto_core::builder::{
    Kind, add_condition, add_step, connect, disconnect, move_step, place_all, placed_flow,
    remove_step, set_field, set_start, tidy,
};
use motto_core::flow::{END, Edge, EdgeKind, Flow, Position, Step};
use motto_core::layout::{Layout, PlacedEdge, Rect, placed};

use super::{Sheet, agent_of, side, side_width};
use crate::diagram::{Trail, draw};
use crate::ui;

/// How close the mouse has to be to a dot, or to a line, to grab it.
const GRAB: f32 = 15.;
const LINE_GRAB: f32 = 8.;
/// How close to a step a line can be let go to still reach it.
const REACH: f32 = 30.;
/// Moving less than this is a click, not a drag.
const CLICK: f32 = 4.;
/// The space the diagram starts from the corner, until the person moves it.
const EDGE: f32 = 24.;

#[derive(Clone, PartialEq)]
pub(super) enum Selected {
    Step(String),
    Line(Edge),
}

/// What the mouse is doing right now.
enum Action {
    Idle,
    /// A kind from the top, on its way to the canvas.
    Drop {
        kind: Kind,
        start: Point<Pixels>,
        at: Point<Pixels>,
    },
    /// A step, being moved. Nothing is written until the mouse is let go.
    Move {
        id: String,
        /// Where in the step the mouse took hold.
        grab: (f32, f32),
        home: (f32, f32),
        to: (f32, f32),
    },
    /// A line, pulled from a dot.
    Link {
        from: String,
        kind: EdgeKind,
        at: (f32, f32),
        start: (f32, f32),
        /// The dot was only clicked. The line follows the mouse until the next click.
        loose: bool,
    },
    /// The whole canvas, with the mouse on an empty spot.
    Pan {
        start: Point<Pixels>,
        from: (f32, f32),
    },
}

pub(super) struct Builder {
    selected: Option<Selected>,
    action: Action,
    /// How far the canvas is moved. `None` shows the diagram from its corner.
    pan: Option<(f32, f32)>,
    /// The dot under the mouse.
    hover: Option<(String, EdgeKind)>,
    /// The way out whose next step is being picked from a list.
    routing: Option<EdgeKind>,
    /// Where the diagram starts on the screen, and the room around it. Both are set while
    /// painting, and the mouse is placed with them.
    origin: Rc<Cell<Point<Pixels>>>,
    area: Rc<Cell<Bounds<Pixels>>>,
    /// What the selected step is told, or asks.
    prompt: Entity<TextareaState>,
}

impl Builder {
    pub(super) fn new(prompt: Entity<TextareaState>) -> Self {
        Self {
            selected: None,
            action: Action::Idle,
            pan: None,
            hover: None,
            routing: None,
            origin: Rc::default(),
            area: Rc::default(),
            prompt,
        }
    }

    /// For another diagram, which starts from its own corner.
    pub(super) fn reset(&mut self) {
        self.pan = None;
        self.hover = None;
    }
}

enum Hit {
    Port(String, EdgeKind),
    Node(String, Rect),
    Line(Edge),
    Nothing,
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// How far `p` is from the segment `a` to `b`.
fn from_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length == 0. {
        0.
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0., 1.)
    };
    distance(p, (a.0 + t * dx, a.1 + t * dy))
}

/// The line as it is drawn, so pressing on the curve finds it.
fn trace(edge: &PlacedEdge) -> Vec<(f32, f32)> {
    if edge.back {
        return edge.points.clone();
    }
    let mut out = vec![edge.points[0]];
    for pair in edge.points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let bend = edge.bend((x0, y0), (x1, y1));
        for i in 1..=12 {
            let t = i as f32 / 12.;
            let u = 1. - t;
            out.push((
                (u * u * u + 3. * u * u * t) * x0 + (3. * u * t * t + t * t * t) * x1,
                u * u * u * y0
                    + 3. * u * u * t * (y0 + bend)
                    + 3. * u * t * t * (y1 - bend)
                    + t * t * t * y1,
            ));
        }
    }
    out
}

fn hit(layout: &Layout, at: (f32, f32)) -> Hit {
    let port = layout
        .ports
        .iter()
        .filter(|p| distance((p.x, p.y), at) <= GRAB)
        .min_by(|a, b| distance((a.x, a.y), at).total_cmp(&distance((b.x, b.y), at)));
    if let Some(port) = port {
        return Hit::Port(port.step.clone(), port.kind);
    }
    // Last first, because that is the one drawn on top.
    let node = layout.nodes.iter().rev().find(|n| {
        let r = n.1;
        at.0 >= r.x && at.0 <= r.x + r.w && at.1 >= r.y && at.1 <= r.y + r.h
    });
    if let Some((id, rect)) = node {
        return Hit::Node(id.clone(), *rect);
    }
    let line = layout.edges.iter().find(|edge| {
        trace(edge)
            .windows(2)
            .any(|pair| from_segment(at, pair[0], pair[1]) <= LINE_GRAB)
    });
    match line {
        Some(edge) => Hit::Line(edge.edge.clone()),
        None => Hit::Nothing,
    }
}

/// The step that a line let go at `at` reaches: the one under it, or else the closest one near.
fn target(layout: &Layout, from: &str, at: (f32, f32)) -> Option<(String, Rect)> {
    let away = |r: &Rect| {
        let dx = (r.x - at.0).max(at.0 - r.x - r.w).max(0.);
        let dy = (r.y - at.1).max(at.1 - r.y - r.h).max(0.);
        distance((dx, dy), (0., 0.))
    };
    // From the last, because that is the one drawn on top.
    let others = layout.nodes.iter().rev().filter(|(id, _)| id != from);
    others
        .map(|(id, r)| (away(r), id, r))
        .filter(|(away, ..)| *away <= REACH)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id, r)| (id.clone(), *r))
}

/// What a way out of a step is called.
fn way(step: &Step, kind: EdgeKind) -> String {
    match (step, kind) {
        (Step::Approval(_), EdgeKind::Next) => "Yes".into(),
        (_, EdgeKind::Next) => "Next".into(),
        (_, EdgeKind::Error) => "On error".into(),
        (_, EdgeKind::Reject) => "No".into(),
        (_, EdgeKind::Else) => "Else".into(),
        (_, EdgeKind::Branch) => "At the same time".into(),
        (Step::Choice(s), EdgeKind::If(n)) => s
            .when
            .get(n)
            .map_or_else(String::new, |w| format!("{}. {}", n + 1, w.condition)),
        (_, EdgeKind::If(n)) => (n + 1).to_string(),
    }
}

/// What a step is told or asks, and what that is called in the file.
fn words(step: &Step) -> Option<(&'static str, &str)> {
    match step {
        Step::Agent(s) => Some(("prompt", &s.prompt)),
        Step::Manager(s) => Some(("prompt", &s.prompt)),
        Step::Approval(s) => Some(("message", &s.message)),
        _ => None,
    }
}

fn access_of(step: &Step) -> Option<Access> {
    match step {
        Step::Agent(s) => Some(s.access),
        Step::Manager(s) => Some(s.access),
        _ => None,
    }
}

fn kind_name(step: &Step) -> &'static str {
    match step {
        Step::Agent(_) => "Agent",
        Step::Manager(_) => "Manager",
        Step::Choice(_) => "Choice",
        Step::Parallel(_) => "Parallel",
        Step::Approval(_) => "Approval",
    }
}

fn small(id: &'static str, label: &'static str) -> Button {
    Button::new(id).label(label).ghost().small()
}

impl Sheet {
    /// Gets the Build tab ready. Only looking at it does not change the file.
    pub fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.builder.pan = None;
        // The file may have changed in the Edit tab since the step or line was picked.
        let still_there = match (&self.builder.selected, &self.parsed) {
            (Some(Selected::Step(id)), Ok(flow)) => flow.steps.contains_key(id),
            (Some(Selected::Line(edge)), Ok(flow)) => flow.edges().contains(edge),
            (None, _) => true,
            _ => false,
        };
        let keep = self.builder.selected.clone().filter(|_| still_there);
        // Picking again shows what the file says now.
        self.select(keep, window, cx);
    }

    /// Like `edit`, but first writes down where every step is, so the others stay where they are
    /// when the lines between them change.
    fn edit_placed(
        &mut self,
        change: impl FnOnce(&str) -> Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(|source| change(&place_all(source)?), window, cx);
    }

    /// Changes the file the way `change` says, or tells why it cannot.
    fn edit(
        &mut self,
        change: impl FnOnce(&str) -> Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.editor.read(cx).value().to_string();
        match change(&source) {
            Ok(next) => {
                self.error = None;
                if next != source {
                    self.save(&next, cx);
                    self.editor
                        .update(cx, |editor, cx| editor.set_value(next, window, cx));
                }
            }
            Err(why) => self.error = Some(why),
        }
        cx.notify();
    }

    /// Picks a step or a line, and shows what the step says.
    pub(super) fn select(
        &mut self,
        what: Option<Selected>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picked = None;
        let text = match &what {
            Some(Selected::Step(id)) => self
                .parsed
                .as_ref()
                .ok()
                .and_then(|flow| words(flow.steps.get(id)?))
                .map(|(_, text)| text.to_owned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.builder.selected = what;
        self.builder.routing = None;
        self.builder.action = Action::Idle;
        self.builder
            .prompt
            .update(cx, |prompt, cx| prompt.set_value(text, window, cx));
        cx.notify();
    }

    /// The person typed in the box under the diagram.
    pub(super) fn prompt_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Selected::Step(id)) = self.builder.selected.clone() else {
            return;
        };
        let text = self.builder.prompt.read(cx).value().to_string();
        let Some(key) = self
            .parsed
            .as_ref()
            .ok()
            .and_then(|flow| words(flow.steps.get(&id)?))
            .filter(|(_, old)| *old != text)
            .map(|(key, _)| key)
        else {
            return;
        };
        self.edit(move |source| set_field(source, &id, key, &text), window, cx);
    }

    fn set_access(&mut self, access: Access, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Selected::Step(id)) = self.builder.selected.clone() {
            let name = access.label().to_lowercase();
            self.edit(
                move |source| set_field(source, &id, "access", &name),
                window,
                cx,
            );
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.builder.selected.clone() else {
            return;
        };
        self.edit_placed(
            |source| match &selected {
                Selected::Step(id) => remove_step(source, id),
                Selected::Line(edge) => disconnect(source, edge),
            },
            window,
            cx,
        );
        if self.error.is_none() {
            self.select(None, window, cx);
        }
    }

    fn mark_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Selected::Step(id)) = self.builder.selected.clone() {
            self.edit(move |source| set_start(source, &id), window, cx);
        }
    }

    fn more_conditions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Selected::Step(id)) = self.builder.selected.clone() {
            self.edit(move |source| add_condition(source, &id), window, cx);
        }
    }

    /// Where the mouse is in the diagram.
    fn local(&self, at: Point<Pixels>) -> (f32, f32) {
        let origin = self.builder.origin.get();
        ((at.x - origin.x).as_f32(), (at.y - origin.y).as_f32())
    }

    fn placed(&self) -> Option<Layout> {
        Some(placed(&placed_flow(self.parsed.as_ref().ok()?)))
    }

    /// Where the canvas is, also while nobody has moved it.
    fn pan(&self, layout: &Layout) -> (f32, f32) {
        self.builder.pan.unwrap_or_else(|| {
            let nodes = layout.nodes.iter().map(|(_, r)| (r.x, r.y));
            let lines = layout.edges.iter().flat_map(|e| &e.points).copied();
            let (x, y) = nodes
                .chain(lines)
                .fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
            (EDGE - x, EDGE - y)
        })
    }

    /// Keeps the canvas where it is from now on, so nothing jumps while something is dragged.
    fn hold(&mut self) {
        if let Some(layout) = self.placed() {
            self.builder.pan = Some(self.pan(&layout));
        }
    }

    fn slide(&mut self, by: (f32, f32), cx: &mut Context<Self>) {
        self.hold();
        if let Some(pan) = &mut self.builder.pan {
            *pan = (pan.0 + by.0, pan.1 + by.1);
        }
        cx.notify();
    }

    fn press(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.hold();
        let Some(layout) = self.placed() else { return };
        let here = self.local(at);
        if let Action::Link { from, kind, .. } = &self.builder.action {
            let (from, kind) = (from.clone(), *kind);
            self.builder.action = Action::Idle;
            return self.link(&layout, from, kind, here, window, cx);
        }
        match hit(&layout, here) {
            Hit::Port(from, kind) => {
                self.builder.action = Action::Link {
                    from,
                    kind,
                    at: here,
                    start: here,
                    loose: false,
                };
            }
            Hit::Node(id, rect) => {
                self.builder.action = Action::Move {
                    id,
                    grab: (here.0 - rect.x, here.1 - rect.y),
                    home: (rect.x, rect.y),
                    to: (rect.x, rect.y),
                };
            }
            Hit::Line(edge) => self.select(Some(Selected::Line(edge)), window, cx),
            Hit::Nothing => {
                self.builder.action = Action::Pan {
                    start: at,
                    from: self.builder.pan.unwrap_or_default(),
                };
            }
        }
        cx.notify();
    }

    fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let here = self.local(at);
        match &mut self.builder.action {
            Action::Idle => {
                let hit = self
                    .builder
                    .area
                    .get()
                    .contains(&at)
                    .then(|| Some(hit(&self.placed()?, here)));
                let hover = match hit.flatten() {
                    Some(Hit::Port(step, kind)) => Some((step, kind)),
                    _ => None,
                };
                if hover == self.builder.hover {
                    return;
                }
                self.builder.hover = hover;
            }
            Action::Drop { at: now, .. } => *now = at,
            Action::Move { grab, to, .. } => *to = (here.0 - grab.0, here.1 - grab.1),
            Action::Link { at: now, .. } => *now = here,
            Action::Pan { start, from } => {
                self.builder.pan = Some((
                    from.0 + (at.x - start.x).as_f32(),
                    from.1 + (at.y - start.y).as_f32(),
                ));
            }
        }
        cx.notify();
    }

    /// Ends a line at `here`. Away from every step, nothing changes.
    fn link(
        &mut self,
        layout: &Layout,
        from: String,
        kind: EdgeKind,
        here: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if let Some((to, _)) = target(layout, &from, here) {
            self.edit_placed(move |source| connect(source, &from, kind, &to), window, cx);
        }
    }

    /// A free spot in the middle of what can be seen.
    fn free_spot(&self, layout: &Layout) -> (f32, f32) {
        let middle = self.local(self.builder.area.get().center());
        let (x, mut y) = (middle.0 - 88., middle.1 - 29.);
        while let Some((_, r)) = layout.nodes.iter().find(|(_, r)| {
            x < r.x + r.w + 12. && r.x < x + 188. && y < r.y + r.h + 12. && r.y < y + 70.
        }) {
            y = r.y + r.h + 30.;
        }
        (x, y)
    }

    fn release(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.local(at);
        // The ghost goes, whatever happens next.
        cx.notify();
        let Some(layout) = self.placed() else { return };
        match std::mem::replace(&mut self.builder.action, Action::Idle) {
            Action::Idle => {}
            Action::Drop { kind, start, .. } => {
                let area = self.builder.area.get();
                let clicked = distance(
                    (at.x.as_f32(), at.y.as_f32()),
                    (start.x.as_f32(), start.y.as_f32()),
                ) < CLICK;
                let (x, y) = if area.contains(&at) {
                    (here.0 - 88., here.1 - 24.)
                } else if clicked {
                    self.free_spot(&layout)
                } else {
                    return;
                };
                let mut made = None;
                self.edit(
                    |source| {
                        let (next, id) = add_step(source, kind, x, y)?;
                        made = Some(id);
                        Ok(next)
                    },
                    window,
                    cx,
                );
                if let Some(id) = made
                    && self.error.is_none()
                {
                    self.open_step(id, window, cx);
                }
            }
            Action::Move { id, home, to, .. } => {
                if distance(home, to) >= CLICK {
                    self.edit(move |source| move_step(source, &id, to.0, to.1), window, cx);
                } else if id == END {
                    self.select(None, window, cx);
                } else {
                    self.open_step(id, window, cx);
                }
            }
            Action::Link {
                from,
                kind,
                start,
                loose,
                ..
            } => {
                if loose || distance(start, here) < CLICK {
                    self.builder.action = Action::Link {
                        from,
                        kind,
                        at: here,
                        start,
                        loose: true,
                    };
                } else {
                    self.link(&layout, from, kind, here, window, cx);
                }
            }
            Action::Pan { start, .. } => {
                let moved = ((at.x - start.x).as_f32(), (at.y - start.y).as_f32());
                if distance(moved, (0., 0.)) < CLICK {
                    self.select(None, window, cx);
                }
            }
        }
    }

    /// Shows a step in the side sheet, and slides the canvas if the sheet would hide the step.
    fn open_step(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.hold();
        let was_open = self.builder.selected.is_some();
        let rect = self
            .placed()
            .and_then(|l| l.nodes.into_iter().find(|(name, _)| *name == id));
        if let (Some((_, rect)), false) = (rect, was_open) {
            let area = self.builder.area.get();
            let width = area.size.width.as_f32();
            let left = width - side_width(width);
            let x = rect.x + self.pan(&Layout::default()).0;
            let over = (x + rect.w + 12. - left).min(x - 12.).max(0.);
            self.slide((-over, 0.), cx);
        }
        self.select(Some(Selected::Step(id)), window, cx);
    }

    /// Sends one way out of the picked step to `to`. For a parallel step, switches a branch.
    fn route(&mut self, kind: EdgeKind, to: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Selected::Step(from)) = self.builder.selected.clone() else {
            return;
        };
        let edge = Edge { from, to, kind };
        let on = self
            .parsed
            .as_ref()
            .is_ok_and(|flow| flow.edges().contains(&edge));
        if kind != EdgeKind::Branch {
            self.builder.routing = None;
        }
        self.edit_placed(
            move |source| {
                if on && kind == EdgeKind::Branch {
                    disconnect(source, &edge)
                } else {
                    connect(source, &edge.from, kind, &edge.to)
                }
            },
            window,
            cx,
        );
    }

    /// The mouse was let go somewhere else. A loose line waits for the next click.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.builder.action, Action::Link { loose: true, .. }) {
            self.builder.action = Action::Idle;
            cx.notify();
        }
    }

    /// The tab: kinds to drop in, the diagram, and what the picked step says.
    pub fn build(&self, cx: &mut Context<Self>) -> AnyElement {
        let Ok(flow) = &self.parsed else {
            return ui::note(
                "Fix the file in the Edit tab first. Then you can build here.",
                cx,
            )
            .p_4()
            .into_any_element();
        };
        let colors = Colors::new(cx);
        let palette = h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(colors.border)
            .children(Kind::ALL.map(|kind| {
                div()
                    .id(SharedString::from(format!("add-{}", kind.label())))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(colors.border)
                    .text_sm()
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.builder.action = Action::Drop {
                                kind,
                                start: event.position,
                                at: event.position,
                            };
                            cx.notify();
                        }),
                    )
                    .child(format!("+ {}", kind.label()))
            }))
            .child(div().flex_1())
            .child(
                small("tidy", "Tidy up").on_click(cx.listener(|this, _, window, cx| {
                    this.edit(tidy, window, cx);
                    this.builder.pan = None;
                })),
            )
            .child(
                small("center", "Center").on_click(cx.listener(|this, _, _, cx| {
                    this.builder.pan = None;
                    cx.notify();
                })),
            );

        let canvas_view = self.surface(flow, colors, cx);

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag(event.position, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.release(event.position, window, cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.cancel(cx)),
            )
            .child(palette)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_stretch()
                    .child(canvas_view)
                    .children(match self.picker(cx) {
                        Some(picker) => Some(picker),
                        None => self.properties(flow, cx),
                    }),
            )
            .into_any_element()
    }

    fn surface(&self, flow: &Flow, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        // The step that is being moved is already where the mouse has it.
        let mut shown = placed_flow(flow);
        if let Action::Move { id, to, home, .. } = &self.builder.action
            && distance(*home, *to) >= CLICK
        {
            shown
                .layout
                .insert(id.clone(), Position { x: to.0, y: to.1 });
        }
        let placed = placed(&shown);
        let pan = self.pan(&placed);
        let mut trail = Trail::default();
        if let Some(Selected::Line(edge)) = &self.builder.selected {
            trail.taken.insert(edge.clone());
        }
        let picked = match &self.builder.selected {
            Some(Selected::Step(id)) => Some(id.as_str()),
            _ => None,
        };
        let diagram = draw(
            &shown,
            placed.clone(),
            &trail,
            picked,
            self.models.read(cx),
            None,
            cx,
        );

        let linking = match &self.builder.action {
            Action::Link { from, kind, at, .. } => Some((from.clone(), *kind, *at)),
            _ => None,
        };
        let dots = placed.ports.iter().map(|port| {
            let is = |step: &str, kind: EdgeKind| port.step == step && port.kind == kind;
            let hot = self.builder.hover.as_ref().is_some_and(|(s, k)| is(s, *k))
                || linking.as_ref().is_some_and(|(s, k, _)| is(s, *k));
            let color = if port.linked || hot {
                colors.primary
            } else {
                colors.muted
            };
            let size = if hot { 18. } else { 12. };
            div()
                .absolute()
                .left(px(port.x - size / 2.))
                .top(px(port.y - size / 2.))
                .size(px(size))
                .rounded_full()
                .border_2()
                .border_color(color)
                .bg(if port.linked || hot {
                    color
                } else {
                    colors.popover
                })
        });
        // A dot that leads nowhere yet says what it is for.
        let names = placed.ports.iter().filter_map(|port| {
            let name = match (port.kind, port.linked) {
                (EdgeKind::Branch, _) => "branch",
                (EdgeKind::Error, false) => "error",
                (EdgeKind::Reject, false) => "no",
                (EdgeKind::Next, false) => "next",
                _ => return None,
            };
            Some(
                div()
                    .absolute()
                    .left(px(port.x - 24.))
                    .top(px(port.y + 6.))
                    .w(px(48.))
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(colors.muted)
                    .child(name),
            )
        });

        // The line that is being pulled jumps to the step it would reach.
        let aim = linking
            .as_ref()
            .and_then(|(from, _, at)| target(&placed, from, *at));
        let line = linking.as_ref().and_then(|(from, kind, at)| {
            let port = placed
                .ports
                .iter()
                .find(|p| p.step == *from && p.kind == *kind)?;
            let a = (port.x, port.y);
            let b = aim.as_ref().map_or(*at, |(_, r)| (r.x + r.w / 2., r.y));
            let bend = ((b.1 - a.1).abs() / 2.).clamp(20., 80.);
            let primary = colors.primary;
            Some(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let at = |(x, y): (f32, f32)| bounds.origin + point(px(x), px(y));
                        let mut path = PathBuilder::stroke(px(2.5));
                        path.move_to(at(a));
                        path.cubic_bezier_to(at(b), at((a.0, a.1 + bend)), at((b.0, b.1 - bend)));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, primary);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
        });
        let glow = aim.map(|(_, r)| {
            div()
                .absolute()
                .left(px(r.x - 4.))
                .top(px(r.y - 4.))
                .w(px(r.w + 8.))
                .h(px(r.h + 8.))
                .rounded(px(12.))
                .border_2()
                .border_color(colors.primary)
                .bg(colors.primary.opacity(0.1))
        });

        let ghost = match &self.builder.action {
            Action::Drop { kind, at, .. } if self.builder.area.get().contains(at) => {
                let (x, y) = self.local(*at);
                Some(
                    div()
                        .absolute()
                        .left(px(x - 88.))
                        .top(px(y - 24.))
                        .w(px(176.))
                        .h(px(48.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(colors.primary)
                        .bg(colors.primary.opacity(0.12))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .child(kind.label()),
                )
            }
            _ => None,
        };

        let (origin, area) = (self.builder.origin.clone(), self.builder.area.clone());
        let content = div()
            .absolute()
            .left(px(pan.0))
            .top(px(pan.1))
            .size(px(1.))
            .child(
                canvas(
                    move |bounds, _, _| origin.set(bounds.origin),
                    |_, _, _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .child(diagram)
            .children(glow)
            .children(dots)
            .children(names)
            .children(line)
            .children(ghost);
        let linking_now = matches!(self.builder.action, Action::Link { .. });
        let cursor = match &self.builder.action {
            Action::Link { .. } => CursorStyle::Crosshair,
            Action::Move { .. } | Action::Pan { .. } => CursorStyle::ClosedHand,
            _ if self.builder.hover.is_some() => CursorStyle::Crosshair,
            _ => CursorStyle::OpenHand,
        };
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .id("build-canvas")
                    .absolute()
                    .size_full()
                    .overflow_hidden()
                    .cursor(cursor)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        let by = event.delta.pixel_delta(px(20.));
                        this.slide((by.x.as_f32(), by.y.as_f32()), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.press(event.position, window, cx)
                        }),
                    )
                    .child(content),
            )
            .when(self.builder.selected.is_none(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .bottom(px(8.))
                        .mr_2()
                        .px_2()
                        .py_1()
                        .rounded(px(8.))
                        .bg(colors.popover)
                        .child(ui::note(
                            if linking_now {
                                "Click the step this should lead to, or an empty spot to stop."
                            } else {
                                "Drag steps anywhere, and the empty canvas to look around. Drag or \
                                 click a dot to connect it."
                            },
                            cx,
                        )),
                )
            })
            .into_any_element()
    }

    /// What the picked step or line is, and what can be changed about it.
    fn properties(&self, flow: &Flow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let border = cx.theme().border;
        let heading = |title: String, about: String, cx: &mut Context<Self>| {
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(ui::note(about, cx)),
                )
                .child(
                    ui::icon_button("close-side", "x", "Close")
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.select(None, window, cx))),
                )
        };
        let label = |text: &'static str| {
            div()
                .pt_2()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let panel = side("build-side", cx).p_3().gap_2();
        let id = match self.builder.selected.as_ref()? {
            Selected::Line(edge) => {
                let step = flow.steps.get(&edge.from)?;
                let to = if edge.to == END { "End" } else { &edge.to };
                return Some(
                    panel
                        .child(heading(
                            format!("{} → {to}", edge.from),
                            way(step, edge.kind),
                            cx,
                        ))
                        .child(
                            h_flex().child(
                                Button::new("remove-line")
                                    .label("Remove line")
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.delete(window, cx)),
                                    ),
                            ),
                        )
                        .into_any_element(),
                );
            }
            Selected::Step(id) => id,
        };
        let step = flow.steps.get(id)?;
        let starts = flow.start == *id;
        let mut kind = kind_name(step).to_owned();
        if starts {
            kind += " · the run starts here";
        }
        let says = words(step).map(|(key, _)| key);
        // A branch has no way out of its own.
        let parallel = flow.parallel_of(id);
        let ways = if parallel.is_some() {
            vec![]
        } else {
            step.ports()
        };
        let edges = flow.edges();
        let routes = ways
            .into_iter()
            .enumerate()
            .map(|(n, kind)| {
                let to: Vec<&str> = edges
                    .iter()
                    .filter(|e| e.from == *id && e.kind == kind)
                    .map(|e| if e.to == END { "End" } else { e.to.as_str() })
                    .collect();
                let goes = match (to.is_empty(), step, kind) {
                    (false, ..) => to.join(", "),
                    (true, Step::Parallel(p), EdgeKind::Next) => {
                        p.next.clone().unwrap_or_else(|| "End".into())
                    }
                    (true, _, EdgeKind::Error) => "Stops the run".into(),
                    _ => "End".into(),
                };
                let open = self.builder.routing == Some(kind);
                let row = Button::new(("way", n))
                    .accessibility_label(format!("{}: {goes}", way(step, kind)))
                    .ghost()
                    .w_full()
                    .h(px(34.))
                    .px_2()
                    .rounded(px(8.))
                    .toggled(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.builder.routing = (!open).then_some(kind);
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .text_sm()
                            .child(ui::note(way(step, kind), cx).flex_1().min_w_0().truncate())
                            .child(div().max_w(px(130.)).truncate().child(goes.clone()))
                            .child(Icon::empty().path("icons/chevron-down.svg").xsmall()),
                    );
                let list = open.then(|| {
                    let ends = (kind != EdgeKind::Branch).then(|| END.to_owned());
                    let steps = flow.steps.iter().filter(|(name, step)| {
                        *name != id && (kind != EdgeKind::Branch || matches!(step, Step::Agent(_)))
                    });
                    let names = steps.map(|(name, _)| name.clone()).chain(ends);
                    v_flex().pl_2().children(names.enumerate().map(|(m, name)| {
                        let shown = if name == END { "End" } else { &name };
                        let on = goes.split(", ").any(|g| g == shown);
                        let shown = shown.to_owned();
                        Button::new(("to", m))
                            .accessibility_label(shown.clone())
                            .ghost()
                            .w_full()
                            .h(px(30.))
                            .px_2()
                            .rounded(px(8.))
                            .toggled(on)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.route(kind, name.clone(), window, cx)
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_2()
                                    .text_sm()
                                    .child(div().size(px(16.)).flex_shrink_0().when(on, |d| {
                                        d.child(Icon::empty().path("icons/check.svg").small())
                                    }))
                                    .child(div().truncate().child(shown)),
                            )
                    }))
                });
                v_flex().w_full().child(row).children(list)
            })
            .collect::<Vec<_>>();
        Some(
            panel
                .child(heading(id.clone(), kind, cx))
                .when_some(says, |d, key| {
                    d.child(label(if key == "prompt" { "Prompt" } else { "Message" }))
                        .child(
                            div()
                                .border_1()
                                .border_color(border)
                                .rounded(px(8.))
                                .child(Textarea::new(&self.builder.prompt).appearance(false)),
                        )
                })
                .when_some(agent_of(step), |d, (agent, model)| {
                    let name = model.map_or_else(
                        || agent.label().to_owned(),
                        |model| self.models.read(cx).name(agent, model),
                    );
                    d.child(label("Model")).child(
                        h_flex().child(Button::new("model").label(name).small().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(Selected::Step(id)) = this.builder.selected.clone() {
                                    this.pick(id, cx);
                                }
                            }),
                        )),
                    )
                })
                .when_some(access_of(step), |d, current| {
                    d.child(label("May")).child(h_flex().gap_1().children(
                        [Access::Read, Access::Edit, Access::Auto].map(|access| {
                            ui::tab(access.label(), access == current).small().on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.set_access(access, window, cx)
                                }),
                            )
                        }),
                    ))
                })
                .when(!routes.is_empty(), |d| {
                    d.child(label("Leads to")).children(routes)
                })
                .when_some(parallel, |d, name| {
                    d.child(ui::note(
                        format!("Runs as part of {name}, which decides what comes after."),
                        cx,
                    ))
                })
                .when(matches!(step, Step::Choice(_)), |d| {
                    d.child(ui::note(
                        "The first condition that is true wins. Write them in the Edit tab.",
                        cx,
                    ))
                    .child(h_flex().child(
                        small("condition", "Add condition").on_click(
                            cx.listener(|this, _, window, cx| this.more_conditions(window, cx)),
                        ),
                    ))
                })
                .child(
                    h_flex()
                        .pt_3()
                        .gap_2()
                        .children((!starts && parallel.is_none()).then(|| {
                            Button::new("start").label("Start here").small().on_click(
                                cx.listener(|this, _, window, cx| this.mark_start(window, cx)),
                            )
                        }))
                        .child(
                            Button::new("delete").label("Delete step").small().on_click(
                                cx.listener(|this, _, window, cx| this.delete(window, cx)),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// The colors the builder paints with, taken once so they can be used in closures.
#[derive(Clone, Copy)]
struct Colors {
    border: Hsla,
    popover: Hsla,
    primary: Hsla,
    muted: Hsla,
    accent: Hsla,
}

impl Colors {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            border: theme.border,
            popover: theme.popover,
            primary: theme.primary,
            muted: theme.muted_foreground,
            accent: theme.accent,
        }
    }
}
