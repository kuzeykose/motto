//! Places a flow top to bottom, for the diagram.

use std::collections::{HashMap, HashSet};

use crate::flow::{END, Edge, EdgeKind, Flow, Step};

pub const NODE_WIDTH: f32 = 176.;
pub const HEADER_HEIGHT: f32 = 58.;
pub const ROW_HEIGHT: f32 = 24.;
const GAP_X: f32 = 20.;
const GAP_Y: f32 = 54.;
const LANE: f32 = 22.;
const MARGIN: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug)]
pub struct PlacedEdge {
    pub edge: Edge,
    pub points: Vec<(f32, f32)>,
    /// Goes back up, so `points` is a square detour around the side and not a curve.
    pub back: bool,
    /// How far a curve at least goes straight down before it turns, so that it also leaves
    /// from below when what it leads to is beside or above.
    pub reach: f32,
}

impl PlacedEdge {
    /// How far the curve from `a` to `b` leans down from `a` and up from `b`.
    pub fn bend(&self, a: (f32, f32), b: (f32, f32)) -> f32 {
        ((b.1 - a.1) / 2.).max(self.reach)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub nodes: Vec<(String, Rect)>,
    pub edges: Vec<PlacedEdge>,
    /// Where lines can be pulled from. Only when the steps are placed by the file.
    pub ports: Vec<Port>,
    pub width: f32,
    pub height: f32,
}

/// A step, or the gap that a long edge passes through.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Slot {
    Node(String),
    Pass(usize, usize),
}

pub fn node_size(flow: &Flow, id: &str) -> (f32, f32) {
    match flow.steps.get(id) {
        None => (90., 32.),
        Some(Step::Choice(s)) => (
            NODE_WIDTH + 90.,
            HEADER_HEIGHT + ROW_HEIGHT * (s.when.len() + 1) as f32,
        ),
        Some(_) => (NODE_WIDTH, HEADER_HEIGHT),
    }
}

pub fn layout(flow: &Flow) -> Layout {
    if flow.is_placed() {
        return trimmed(placed(flow));
    }
    let edges = flow.edges();
    let mut out: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, edge) in edges.iter().enumerate() {
        out.entry(&edge.from).or_default().push(i);
    }

    // Depth-first from every root: finds loops and an order that respects all other edges.
    // Last edge first, because the order is reversed: that keeps the file's order left to right.
    let mut order: Vec<&str> = Vec::new();
    let mut back: HashSet<usize> = HashSet::new();
    let mut state: HashMap<&str, bool> = HashMap::new();
    let roots = std::iter::once(flow.start.as_str()).chain(flow.steps.keys().map(String::as_str));
    for root in roots {
        if state.contains_key(root) {
            continue;
        }
        state.insert(root, true);
        let mut stack = vec![(root, 0)];
        while let Some((id, at)) = stack.last_mut() {
            let next = out
                .get(id)
                .and_then(|list| list.iter().rev().nth(*at))
                .copied();
            *at += 1;
            match next {
                Some(i) => {
                    let to = edges[i].to.as_str();
                    match state.get(to) {
                        Some(true) => {
                            back.insert(i);
                        }
                        Some(false) => {}
                        None => {
                            state.insert(to, true);
                            stack.push((to, 0));
                        }
                    }
                }
                None => {
                    state.insert(id, false);
                    order.push(id);
                    stack.pop();
                }
            }
        }
    }
    order.reverse();

    let mut rank: HashMap<&str, usize> = HashMap::new();
    for &id in &order {
        let mine = *rank.entry(id).or_insert(0);
        for &i in out.get(id).into_iter().flatten() {
            if !back.contains(&i) {
                let to = rank.entry(&edges[i].to).or_insert(0);
                *to = (*to).max(mine + 1);
            }
        }
    }
    if let Some(end) = rank.get(END).copied() {
        let last = rank.values().copied().max().unwrap_or(0);
        rank.insert(END, last.max(end));
    }

    let mut rows: Vec<Vec<Slot>> = vec![vec![]; rank.values().max().map_or(0, |m| m + 1)];
    for &id in &order {
        rows[rank[id]].push(Slot::Node(id.into()));
    }
    let mut above: HashMap<Slot, Vec<Slot>> = HashMap::new();
    let mut chains: HashMap<usize, Vec<Slot>> = HashMap::new();
    for (i, edge) in edges.iter().enumerate() {
        if back.contains(&i) {
            continue;
        }
        let mut chain = vec![Slot::Node(edge.from.clone())];
        for r in rank[edge.from.as_str()] + 1..rank[edge.to.as_str()] {
            rows[r].push(Slot::Pass(i, r));
            chain.push(Slot::Pass(i, r));
        }
        chain.push(Slot::Node(edge.to.clone()));
        for pair in chain.windows(2) {
            above
                .entry(pair[1].clone())
                .or_default()
                .push(pair[0].clone());
        }
        chains.insert(i, chain);
    }

    let slot_size = |slot: &Slot| match slot {
        Slot::Node(id) => node_size(flow, id),
        Slot::Pass(..) => (18., 0.),
    };
    let row_width = |row: &[Slot]| {
        row.iter().map(|s| slot_size(s).0).sum::<f32>() + GAP_X * row.len().saturating_sub(1) as f32
    };
    let widest = rows.iter().map(|r| row_width(r)).fold(0., f32::max);

    let mut rects: HashMap<Slot, Rect> = HashMap::new();
    let mut y = MARGIN;
    for row in &mut rows {
        // Each slot wants to sit under whatever leads to it.
        let wish = |slot: &Slot| {
            let parents = above.get(slot).map_or(&[][..], |p| p);
            let sum: f32 = parents
                .iter()
                .filter_map(|p| rects.get(p))
                .map(|r| r.x + r.w / 2.)
                .sum();
            if parents.is_empty() {
                widest / 2.
            } else {
                sum / parents.len() as f32
            }
        };
        row.sort_by(|a, b| wish(a).total_cmp(&wish(b)));
        let height = row.iter().map(|s| slot_size(s).1).fold(0., f32::max);
        let mut x = MARGIN + (widest - row_width(row)) / 2.;
        let placed: Vec<_> = row
            .iter()
            .map(|slot| {
                let (w, h) = slot_size(slot);
                let rect = Rect {
                    x,
                    y,
                    w,
                    h: if h == 0. { height } else { h },
                };
                x += w + GAP_X;
                (slot.clone(), rect)
            })
            .collect();
        rects.extend(placed);
        y += height + GAP_Y;
    }

    let mut lanes = 0;
    let placed_edges = edges
        .iter()
        .enumerate()
        .map(|(i, edge)| {
            let from = rects[&Slot::Node(edge.from.clone())];
            let to = rects[&Slot::Node(edge.to.clone())];
            // Edges leave in the order of where they go, so they do not cross at the start.
            let mut siblings: Vec<_> = out[edge.from.as_str()]
                .iter()
                .filter(|s| !back.contains(s))
                .map(|&s| (rects[&chains[&s][1]], s))
                .map(|(r, s)| (r.x + r.w / 2., s))
                .collect();
            siblings.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let nth = siblings.iter().position(|&(_, s)| s == i).unwrap_or(0) as f32;
            let port = from.x + from.w * (nth + 1.) / (siblings.len() + 1) as f32;
            let points = if back.contains(&i) {
                lanes += 1;
                let lane = MARGIN + widest + LANE * lanes as f32;
                // A condition leaves from its own row; anything else from the middle.
                let exit = match edge.kind {
                    EdgeKind::If(n) => from.y + HEADER_HEIGHT + ROW_HEIGHT * (n as f32 + 0.5),
                    EdgeKind::Else => from.y + from.h - ROW_HEIGHT * 0.5,
                    _ => from.y + from.h * 0.5,
                };
                // Enters from above, where no neighbour is in the way.
                let (x, above) = (to.x + to.w * 0.8, to.y - 18.);
                vec![
                    (from.x + from.w, exit),
                    (lane, exit),
                    (lane, above),
                    (x, above),
                    (x, to.y),
                ]
            } else {
                let mut points = vec![(port, from.y + from.h)];
                for slot in &chains[&i] {
                    if let Slot::Pass(..) = slot {
                        let r = rects[slot];
                        points.push((r.x + r.w / 2., r.y));
                        points.push((r.x + r.w / 2., r.y + r.h));
                    }
                }
                points.push((to.x + to.w / 2., to.y));
                points
            };
            PlacedEdge {
                edge: edge.clone(),
                points,
                back: back.contains(&i),
                reach: 0.,
            }
        })
        .collect();

    let nodes = rows
        .iter()
        .flatten()
        .filter_map(|slot| match slot {
            Slot::Node(id) => Some((id.clone(), rects[slot])),
            Slot::Pass(..) => None,
        })
        .collect();
    Layout {
        nodes,
        edges: placed_edges,
        ports: Vec::new(),
        width: MARGIN * 2. + widest + LANE * lanes as f32,
        height: y - GAP_Y + MARGIN,
    }
}

/// Where a line from a step starts, and whether something is attached to it.
#[derive(Clone, Debug)]
pub struct Port {
    pub step: String,
    pub kind: EdgeKind,
    pub x: f32,
    pub y: f32,
    pub linked: bool,
}

/// Moves the diagram so that it starts at the margin, wherever on the canvas it was built.
fn trimmed(mut layout: Layout) -> Layout {
    let lines = layout.edges.iter().flat_map(|e| &e.points).copied();
    let corners = layout.nodes.iter().map(|(_, r)| (r.x, r.y));
    let (x, y) = lines
        .chain(corners)
        .fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
    let (dx, dy) = (MARGIN - x, MARGIN - y);
    for (_, rect) in &mut layout.nodes {
        rect.x += dx;
        rect.y += dy;
    }
    for at in layout.edges.iter_mut().flat_map(|e| &mut e.points) {
        *at = (at.0 + dx, at.1 + dy);
    }
    for port in &mut layout.ports {
        port.x += dx;
        port.y += dy;
    }
    layout.width += dx;
    layout.height += dy;
    layout
}

/// The diagram as the builder placed it: each step exactly where the file says, which can be
/// left of or above the start, and each line leaving from the port of its kind.
pub fn placed(flow: &Flow) -> Layout {
    let edges = flow.edges();
    let at = |id: &str| flow.layout.get(id).map(|p| (p.x, p.y));
    let mut rects: HashMap<&str, Rect> = HashMap::new();
    for id in flow.steps.keys() {
        let (x, y) = at(id).unwrap_or_default();
        let (w, h) = node_size(flow, id);
        rects.insert(id, Rect { x, y, w, h });
    }
    let left = rects.values().map(|r| r.x).fold(f32::MAX, f32::min);
    let right = rects.values().map(|r| r.x + r.w).fold(f32::MIN, f32::max);
    let bottom = rects.values().map(|r| r.y + r.h).fold(f32::MIN, f32::max);
    let (w, h) = node_size(flow, END);
    let (x, y) = at(END).unwrap_or(((left + right - w) / 2., bottom + GAP_Y));
    rects.insert(END, Rect { x, y, w, h });
    let right = right.max(x + w);
    let bottom = bottom.max(y + h);

    let mut ports = Vec::new();
    for (id, step) in &flow.steps {
        // A branch has no way out of its own: the parallel step decides what is next.
        if flow.parallel_of(id).is_some() {
            continue;
        }
        let kinds = step.ports();
        let rect = rects[id.as_str()];
        for (k, &kind) in kinds.iter().enumerate() {
            let linked = match (step, kind) {
                (Step::Parallel(p), EdgeKind::Next) => p.next.is_some(),
                _ => edges.iter().any(|e| e.from == *id && e.kind == kind),
            };
            ports.push(Port {
                step: id.clone(),
                kind,
                x: rect.x + rect.w * (k + 1) as f32 / (kinds.len() + 1) as f32,
                y: rect.y + rect.h,
                linked,
            });
        }
    }

    let mut lanes = 0;
    let mut far = right;
    let placed_edges = edges
        .iter()
        .map(|edge| {
            let from = rects[edge.from.as_str()];
            let to = rects[edge.to.as_str()];
            let start = ports
                .iter()
                .find(|p| p.step == edge.from && p.kind == edge.kind)
                .map_or((from.x + from.w / 2., from.y + from.h), |p| (p.x, p.y));
            let end = (to.x + to.w / 2., to.y);
            // Straight above there is no room for a curve, so the line goes around the two.
            let beside = to.x > from.x + from.w || to.x + to.w < from.x;
            let back = to.y < from.y + from.h && !beside;
            let points = if back {
                lanes += 1;
                let lane = (from.x + from.w).max(to.x + to.w) + LANE + 8. * (lanes - 1) as f32;
                far = far.max(lane);
                let (below, above) = (start.1 + 18., end.1 - 18.);
                vec![
                    start,
                    (start.0, below),
                    (lane, below),
                    (lane, above),
                    (end.0, above),
                    end,
                ]
            } else {
                vec![start, end]
            };
            PlacedEdge {
                edge: edge.clone(),
                points,
                back,
                reach: 44.,
            }
        })
        .collect();

    let mut nodes: Vec<(String, Rect)> = flow
        .steps
        .keys()
        .map(|id| (id.clone(), rects[id.as_str()]))
        .collect();
    nodes.push((END.into(), rects[END]));
    Layout {
        nodes,
        edges: placed_edges,
        ports,
        width: far + MARGIN,
        height: bottom + MARGIN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::STARTER_FLOWS;

    #[test]
    fn starter_flows_do_not_overlap() {
        for (name, source) in STARTER_FLOWS {
            let flow = Flow::parse(source).unwrap_or_else(|e| panic!("{name}: {e}"));
            let layout = layout(&flow);
            assert_eq!(layout.nodes.len(), flow.steps.len() + 1, "{name}");
            for (i, (a, ra)) in layout.nodes.iter().enumerate() {
                for (b, rb) in &layout.nodes[i + 1..] {
                    let apart = ra.x + ra.w <= rb.x
                        || rb.x + rb.w <= ra.x
                        || ra.y + ra.h <= rb.y
                        || rb.y + rb.h <= ra.y;
                    assert!(apart, "{name}: {a} overlaps {b}");
                }
            }
        }
    }

    #[test]
    fn loops_go_back_up() {
        let flow = Flow::parse(
            "name='x'\nstart='a'\n[steps.a]\ntype='agent'\nagent='grok'\nprompt=''\nnext='c'\n\
             [steps.c]\ntype='choice'\ndefault='end'\nwhen=[{if='a.runs < 3',next='a'}]",
        )
        .unwrap();
        let back: Vec<_> = layout(&flow).edges.into_iter().filter(|e| e.back).collect();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].edge.to, "a");
    }
}
