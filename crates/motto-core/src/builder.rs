//! The edits a person makes while building a diagram: add, move, connect and remove steps.
//!
//! Each one takes the text of the flow file and gives back the new text, so comments and the
//! order of the file stay. A change that would make the file wrong gives back the reason instead.

use std::collections::HashSet;

use indexmap::IndexMap;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::flow::{END, Edge, EdgeKind, Flow, Position, Step};
use crate::layout::{Rect, layout, node_size, placed};

/// What a person can drop into a diagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Manager,
    Choice,
    Parallel,
    Approval,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Agent,
        Kind::Manager,
        Kind::Choice,
        Kind::Parallel,
        Kind::Approval,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Agent => "Agent",
            Kind::Manager => "Manager",
            Kind::Choice => "Choice",
            Kind::Parallel => "Parallel",
            Kind::Approval => "Approval",
        }
    }

    /// What it is called in the file, and the start of its name.
    fn id(self) -> &'static str {
        match self {
            Kind::Agent => "agent",
            Kind::Manager => "manager",
            Kind::Choice => "choice",
            Kind::Parallel => "parallel",
            Kind::Approval => "approval",
        }
    }
}

fn open(source: &str) -> Result<DocumentMut, String> {
    source
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())
}

/// The new text, if it is still a good flow.
fn finish(doc: DocumentMut) -> Result<String, String> {
    let text = doc.to_string();
    Flow::parse(&text)?;
    Ok(text)
}

/// The steps, whether the file writes them as `[steps.a]` tables or in one inline table.
fn steps(doc: &mut DocumentMut) -> Result<&mut dyn TableLike, String> {
    doc.get_mut("steps")
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| "This file has no steps.".into())
}

/// Adds a step table. An inline `steps` cannot have a blank line in front of it.
fn insert_step(doc: &mut DocumentMut, id: &str, mut table: Table) -> Result<(), String> {
    if doc.get("steps").and_then(Item::as_inline_table).is_some() {
        table.decor_mut().set_prefix("");
    }
    steps(doc)?.insert(id, Item::Table(table));
    Ok(())
}

fn step<'a>(doc: &'a mut DocumentMut, id: &str) -> Result<&'a mut dyn TableLike, String> {
    steps(doc)?
        .get_mut(id)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("There is no step `{id}`."))
}

/// Sets a text, keeping the comment after the old one.
fn set_text(table: &mut dyn TableLike, key: &str, text: &str) {
    let mut new = text_value(text);
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    table.insert(key, Item::Value(new));
}

/// A few lines are written as lines, not as one line full of `\n`.
fn text_value(text: &str) -> Value {
    if text.contains('\n') {
        let escaped = text.replace('\\', "\\\\").replace("\"\"\"", "\"\"\\\"");
        let doc = format!("v = \"\"\"\n{escaped}\"\"\"\n").parse::<DocumentMut>();
        if let Some(value) = doc.ok().and_then(|d| d["v"].as_value().cloned()) {
            return value;
        }
    }
    Value::from(text)
}

/// Does something with each condition of a choice, written either way.
fn each_when(item: &mut Item, mut f: impl FnMut(usize, &mut dyn TableLike)) {
    if let Some(list) = item.as_array_mut() {
        for (i, entry) in list.iter_mut().enumerate() {
            if let Some(table) = entry.as_inline_table_mut() {
                f(i, table);
            }
        }
    } else if let Some(list) = item.as_array_of_tables_mut() {
        for (i, table) in list.iter_mut().enumerate() {
            f(i, table);
        }
    }
}

fn set_place(doc: &mut DocumentMut, id: &str, x: f32, y: f32) -> Result<(), String> {
    if !doc.contains_key("layout") {
        let mut table = Table::new();
        table.decor_mut().set_prefix("\n");
        doc.insert("layout", Item::Table(table));
    }
    let mut place = InlineTable::new();
    place.insert("x", Value::from(x.round() as i64));
    place.insert("y", Value::from(y.round() as i64));
    doc.get_mut("layout")
        .and_then(Item::as_table_like_mut)
        .ok_or("`layout` has to be a table.")?
        .insert(id, Item::Value(Value::InlineTable(place)));
    Ok(())
}

/// The flow with a place for every step: where the diagram would have put it. Steps that were
/// added by hand after the others were placed go in a row below. The end gets a place too, or it
/// would move along whenever a step does.
pub fn placed_flow(flow: &Flow) -> Flow {
    let mut out = steps_placed(flow);
    if !out.layout.contains_key(END) {
        let nodes = placed(&out).nodes;
        if let Some((_, r)) = nodes.iter().find(|(id, _)| id == END) {
            let place = Position {
                x: r.x.round(),
                y: r.y.round(),
            };
            out.layout.insert(END.into(), place);
        }
    }
    out
}

fn steps_placed(flow: &Flow) -> Flow {
    let mut out = flow.clone();
    if flow.is_placed() {
        return out;
    }
    let own = Flow {
        layout: IndexMap::new(),
        ..flow.clone()
    };
    let auto = layout(&own);
    let placed: Vec<Rect> = flow
        .steps
        .keys()
        .filter_map(|id| {
            let at = flow.layout.get(id)?;
            let (w, h) = node_size(flow, id);
            Some(Rect {
                x: at.x,
                y: at.y,
                w,
                h,
            })
        })
        .collect();
    let mut row = (
        24.,
        placed.iter().map(|r| r.y + r.h).fold(0., f32::max) + 54.,
    );
    for id in flow
        .steps
        .keys()
        .filter(|id| !flow.layout.contains_key(*id))
    {
        let (x, y) = if placed.is_empty() {
            auto.nodes
                .iter()
                .find(|(name, _)| name == id)
                .map_or((0., 0.), |(_, r)| (r.x, r.y))
        } else {
            let at = row;
            row.0 += node_size(flow, id).0 + 20.;
            at
        };
        // As it is written in the file.
        let place = Position {
            x: x.round(),
            y: y.round(),
        };
        out.layout.insert(id.clone(), place);
    }
    out
}

/// Writes down where `placed_flow` puts the steps that have no place yet.
pub fn place_all(source: &str) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    if flow.is_placed() && flow.layout.contains_key(END) {
        return Ok(source.into());
    }
    let mut doc = open(source)?;
    for (id, at) in &placed_flow(&flow).layout {
        if !flow.layout.contains_key(id) {
            set_place(&mut doc, id, at.x, at.y)?;
        }
    }
    finish(doc)
}

/// Puts every step where the diagram would have put it.
pub fn tidy(source: &str) -> Result<String, String> {
    let mut doc = open(source)?;
    doc.remove("layout");
    place_all(&doc.to_string())
}

pub fn move_step(source: &str, id: &str, x: f32, y: f32) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    if id != END && !flow.steps.contains_key(id) {
        return Err(format!("There is no step `{id}`."));
    }
    let mut doc = open(&place_all(source)?)?;
    set_place(&mut doc, id, x, y)?;
    finish(doc)
}

fn fresh(taken: &HashSet<String>, base: &str) -> String {
    (1..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or_default()
}

fn new_step(kind: Kind) -> Table {
    let mut table = Table::new();
    table.decor_mut().set_prefix("\n");
    table.insert("type", value(kind.id()));
    match kind {
        Kind::Agent | Kind::Manager => {
            table.insert("agent", value("claude"));
            table.insert("prompt", value("{{input}}"));
        }
        Kind::Approval => {
            table.insert("message", value("Go on?"));
        }
        Kind::Choice | Kind::Parallel => {}
    }
    table
}

/// Adds a step with its top left corner at `x`, `y`. A parallel step comes with two agents to
/// run, as it cannot do without. Gives the new text and the name of the step.
pub fn add_step(source: &str, kind: Kind, x: f32, y: f32) -> Result<(String, String), String> {
    let source = place_all(source)?;
    let flow = Flow::parse(&source)?;
    let mut doc = open(&source)?;
    let mut taken: HashSet<String> = flow.steps.keys().cloned().collect();
    let id = fresh(&taken, kind.id());
    taken.insert(id.clone());

    let mut table = new_step(kind);
    let mut more = Vec::new();
    match kind {
        Kind::Choice => {
            let mut when = Array::new();
            // The last agent is what a person most likely wants to ask about.
            let last = flow
                .steps
                .iter()
                .rev()
                .find(|(_, step)| matches!(step, Step::Agent(_)));
            if let Some((agent, _)) = last {
                let mut entry = InlineTable::new();
                entry.insert("if", Value::from(format!("{agent}.ok")));
                entry.insert("next", Value::from(END));
                when.push(Value::InlineTable(entry));
            }
            table.insert("when", value(when));
            table.insert("default", value(END));
        }
        Kind::Parallel => {
            let mut branches = Array::new();
            for n in 0..2 {
                let name = fresh(&taken, Kind::Agent.id());
                taken.insert(name.clone());
                branches.push(name.as_str());
                more.push((name, x - 100. + 196. * n as f32, y + 120.));
            }
            table.insert("branches", value(branches));
        }
        _ => {}
    }
    insert_step(&mut doc, &id, table)?;
    set_place(&mut doc, &id, x, y)?;
    for (name, x, y) in more {
        insert_step(&mut doc, &name, new_step(Kind::Agent))?;
        set_place(&mut doc, &name, x, y)?;
    }
    Ok((finish(doc)?, id))
}

/// Makes the line from `from`, of that kind, go to `to`.
pub fn connect(source: &str, from: &str, kind: EdgeKind, to: &str) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    let Some(this) = flow.steps.get(from) else {
        return Err(format!("There is no step `{from}`."));
    };
    if to != END && !flow.steps.contains_key(to) {
        return Err(format!("There is no step `{to}`."));
    }
    if !this.ports().contains(&kind) {
        return Err(format!("`{from}` has no way out like that."));
    }
    let mut doc = open(source)?;
    match kind {
        EdgeKind::Next if to == END => {
            step(&mut doc, from)?.remove("next");
        }
        EdgeKind::Next => set_text(step(&mut doc, from)?, "next", to),
        EdgeKind::Error => set_text(step(&mut doc, from)?, "on_error", to),
        EdgeKind::Reject => set_text(step(&mut doc, from)?, "on_reject", to),
        EdgeKind::Else => set_text(step(&mut doc, from)?, "default", to),
        EdgeKind::If(n) => {
            let table = step(&mut doc, from)?;
            if let Some(when) = table.get_mut("when") {
                each_when(when, |i, entry| {
                    if i == n {
                        set_text(entry, "next", to)
                    }
                });
            }
        }
        EdgeKind::Branch => {
            match flow.steps.get(to) {
                Some(Step::Agent(a)) if a.next.is_none() && a.on_error.is_none() => {}
                Some(Step::Agent(_)) => {
                    return Err(format!(
                        "`{to}` already leads somewhere. Remove its lines before it becomes a branch."
                    ));
                }
                _ => return Err("A parallel step can only run agent steps.".into()),
            }
            let branches = step(&mut doc, from)?
                .get_mut("branches")
                .and_then(Item::as_array_mut)
                .ok_or("This step has no branches.")?;
            if !branches.iter().any(|b| b.as_str() == Some(to)) {
                branches.push(to);
            }
        }
    }
    finish(doc)
}

/// Takes a line away: what it led to is now the end, or nothing.
pub fn disconnect(source: &str, edge: &Edge) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    // The file may have changed since the line was picked.
    if !flow.edges().contains(edge) {
        return Err("That line is not in the file any more.".into());
    }
    // The line of a branch to what comes after is the parallel step's own `next`.
    // An agent can be a branch of several parallel steps. The line is the one that leads to
    // `edge.to`. When two of them lead to the same place their lines are drawn as one, so
    // removing it ends both.
    let owners: Vec<&str> = flow
        .steps
        .iter()
        .filter_map(|(name, step)| match step {
            Step::Parallel(p)
                if p.branches.contains(&edge.from)
                    && p.next.as_deref().unwrap_or(END) == edge.to =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    let mut doc = open(source)?;
    if edge.kind == EdgeKind::Next && !owners.is_empty() {
        for parallel in owners {
            step(&mut doc, parallel)?.remove("next");
        }
        return finish(doc);
    }
    let (from, kind) = (edge.from.as_str(), edge.kind);
    let table = step(&mut doc, from)?;
    match kind {
        EdgeKind::Next => {
            table.remove("next");
        }
        EdgeKind::Error => {
            table.remove("on_error");
        }
        EdgeKind::Reject => {
            table.remove("on_reject");
        }
        EdgeKind::Else => set_text(table, "default", END),
        EdgeKind::If(n) => {
            if let Some(when) = table.get_mut("when") {
                each_when(when, |i, entry| {
                    if i == n {
                        set_text(entry, "next", END)
                    }
                });
            }
        }
        EdgeKind::Branch => {
            if let Some(list) = table.get_mut("branches").and_then(Item::as_array_mut) {
                list.retain(|b| b.as_str() != Some(edge.to.as_str()));
            }
        }
    }
    finish(doc)
}

/// Takes a step out, and every line that led to it. Those lines go to the end.
pub fn remove_step(source: &str, id: &str) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    if !flow.steps.contains_key(id) {
        return Err(format!("There is no step `{id}`."));
    }
    if flow.steps.len() == 1 {
        return Err("A diagram needs at least one step.".into());
    }
    let mut doc = open(source)?;
    // A parallel step that lost its last branch has nothing left to do.
    let mut queue = vec![id.to_owned()];
    while let Some(gone) = queue.pop() {
        let others: Vec<String> = steps(&mut doc)?
            .iter()
            .map(|(name, _)| name.to_owned())
            .filter(|name| *name != gone)
            .collect();
        for name in others {
            let table = step(&mut doc, &name)?;
            for key in ["next", "on_error", "on_reject"] {
                if table.get(key).and_then(Item::as_str) == Some(gone.as_str()) {
                    table.remove(key);
                }
            }
            if table.get("default").and_then(Item::as_str) == Some(gone.as_str()) {
                set_text(table, "default", END);
            }
            if let Some(when) = table.get_mut("when") {
                each_when(when, |_, entry| {
                    if entry.get("next").and_then(Item::as_str) == Some(gone.as_str()) {
                        set_text(entry, "next", END);
                    }
                });
            }
            if let Some(list) = table.get_mut("branches").and_then(Item::as_array_mut) {
                list.retain(|b| b.as_str() != Some(gone.as_str()));
                if list.is_empty() {
                    queue.push(name);
                }
            }
        }
        steps(&mut doc)?.remove(&gone);
        if let Some(places) = doc.get_mut("layout").and_then(Item::as_table_like_mut) {
            places.remove(&gone);
        }
    }
    let first = steps(&mut doc)?
        .iter()
        .next()
        .map(|(name, _)| name.to_owned());
    let start = doc.get("start").and_then(Item::as_str).map(str::to_owned);
    if let (Some(first), Some(start)) = (first, start)
        && !steps(&mut doc)?.contains_key(&start)
    {
        set_text(doc.as_table_mut(), "start", &first);
    }
    finish(doc)
}

pub fn set_start(source: &str, id: &str) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    if !flow.steps.contains_key(id) {
        return Err(format!("There is no step `{id}`."));
    }
    let mut doc = open(source)?;
    set_text(doc.as_table_mut(), "start", id);
    finish(doc)
}

/// Changes what a step says or may do: `prompt`, `message` or `access`. `read` is what
/// `access` is without being written.
pub fn set_field(source: &str, id: &str, key: &str, text: &str) -> Result<String, String> {
    if !["prompt", "message", "access"].contains(&key) {
        return Err(format!("`{key}` cannot be changed here."));
    }
    let mut doc = open(source)?;
    let table = step(&mut doc, id)?;
    if key == "access" && text == "read" {
        table.remove(key);
    } else {
        set_text(table, key, text);
    }
    finish(doc)
}

/// Adds a condition to a choice, for the person to complete.
pub fn add_condition(source: &str, id: &str) -> Result<String, String> {
    let flow = Flow::parse(source)?;
    if !matches!(flow.steps.get(id), Some(Step::Choice(_))) {
        return Err(format!("`{id}` is not a choice."));
    }
    let subject = flow
        .steps
        .iter()
        .rev()
        .find(|(name, step)| name.as_str() != id && matches!(step, Step::Agent(_)))
        .map_or("input".to_owned(), |(name, _)| format!("{name}.ok"));
    let mut doc = open(source)?;
    let mut entry = InlineTable::new();
    entry.insert("if", Value::from(subject));
    entry.insert("next", Value::from(END));
    let table = step(&mut doc, id)?;
    if let Some(when) = table.get_mut("when") {
        if let Some(list) = when.as_array_mut() {
            list.push(Value::InlineTable(entry));
        } else if let Some(list) = when.as_array_of_tables_mut() {
            let mut next = Table::new();
            for (key, item) in entry.iter() {
                next.insert(key, Item::Value(item.clone()));
            }
            list.push(next);
        }
    } else {
        let mut list = Array::new();
        list.push(Value::InlineTable(entry));
        table.insert("when", value(list));
    }
    finish(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::STARTER_FLOWS;

    const SMALL: &str = "# mine\nname = 'x'\nstart = 'a'\n\n[steps.a]\ntype = 'agent'\n\
        agent = 'claude'\nprompt = 'hi'\nnext = 'b'\n\n[steps.b]\ntype = 'agent'\n\
        agent = 'grok'\nprompt = '{{a.output}}'\n";

    fn parse(source: &str) -> Flow {
        Flow::parse(source).unwrap_or_else(|e| panic!("{e}\n{source}"))
    }

    fn has(flow: &Flow, from: &str, kind: EdgeKind, to: &str) -> bool {
        flow.edges()
            .iter()
            .any(|e| e.from == from && e.kind == kind && e.to == to)
    }

    #[test]
    fn every_kind_can_be_dropped_in() {
        let mut source = SMALL.to_owned();
        for (n, kind) in Kind::ALL.into_iter().enumerate() {
            let (next, id) = add_step(&source, kind, 300., 40. + 10. * n as f32).unwrap();
            source = next;
            let flow = parse(&source);
            assert!(flow.steps.contains_key(&id), "{id}");
            assert_eq!(flow.layout[&id].x, 300.);
            assert!(flow.is_placed());
        }
        let flow = parse(&source);
        // A parallel step comes with its two branches.
        assert_eq!(flow.steps.len(), 2 + 5 + 2);
        assert!(source.starts_with("# mine\n"));
        assert!(matches!(&flow.steps["choice-1"], Step::Choice(c) if c.when.len() == 1));
    }

    #[test]
    fn lines_are_made_and_taken_away() {
        let (source, fork) = add_step(SMALL, Kind::Choice, 200., 200.).unwrap();
        let (source, ask) = add_step(&source, Kind::Approval, 0., 400.).unwrap();
        let source = connect(&source, "b", EdgeKind::Next, &fork).unwrap();
        let source = connect(&source, &fork, EdgeKind::If(0), &ask).unwrap();
        let source = connect(&source, &fork, EdgeKind::Else, "a").unwrap();
        let source = connect(&source, &ask, EdgeKind::Reject, "b").unwrap();
        let flow = parse(&source);
        assert!(has(&flow, "b", EdgeKind::Next, &fork));
        assert!(has(&flow, &fork, EdgeKind::If(0), &ask));
        assert!(has(&flow, &fork, EdgeKind::Else, "a"));
        assert!(has(&flow, &ask, EdgeKind::Reject, "b"));

        let edge = |from: &str, kind, to: &str| Edge {
            from: from.into(),
            to: to.into(),
            kind,
        };
        let source = disconnect(&source, &edge(&fork, EdgeKind::If(0), &ask)).unwrap();
        let source = disconnect(&source, &edge(&ask, EdgeKind::Reject, "b")).unwrap();
        let flow = parse(&source);
        assert!(has(&flow, &fork, EdgeKind::If(0), END));
        assert!(has(&flow, &ask, EdgeKind::Reject, END));
        assert!(connect(&source, "a", EdgeKind::Reject, "b").is_err());
        assert!(connect(&source, "a", EdgeKind::Next, "nowhere").is_err());
    }

    #[test]
    fn branches_are_added_and_leave_their_own_lines() {
        let (source, fork) = add_step(SMALL, Kind::Parallel, 100., 100.).unwrap();
        // A step that nothing leads to can be a branch right away.
        let (source, loose) = add_step(&source, Kind::Agent, 400., 100.).unwrap();
        let source = connect(&source, &fork, EdgeKind::Branch, &loose).unwrap();
        let source = connect(&source, &fork, EdgeKind::Next, "a").unwrap();
        let flow = parse(&source);
        assert!(has(&flow, &fork, EdgeKind::Branch, &loose));
        assert_eq!(flow.parallel_of(&loose), Some(fork.as_str()));
        // The line from a branch to what follows is the parallel step's.
        let line = Edge {
            from: loose.clone(),
            to: "a".into(),
            kind: EdgeKind::Next,
        };
        assert!(flow.edges().contains(&line));
        let flow = parse(&disconnect(&source, &line).unwrap());
        assert!(has(&flow, &loose, EdgeKind::Next, END));
        // `a` leads to `b`, which cannot become a branch.
        assert!(connect(&source, &fork, EdgeKind::Branch, "b").is_err());
        assert!(connect(&source, &fork, EdgeKind::Branch, &fork).is_err());
    }

    #[test]
    fn steps_written_in_one_line_can_be_built_on() {
        let inline =
            "name='x'\nstart='a'\nsteps = {a = {type='agent', agent='grok', prompt='hi'}}\n";
        let (source, id) = add_step(inline, Kind::Agent, 200., 100.).unwrap();
        let source = connect(&source, "a", EdgeKind::Next, &id).unwrap();
        let flow = parse(&source);
        assert!(has(&flow, "a", EdgeKind::Next, &id));
        let source = remove_step(&source, &id).unwrap();
        assert_eq!(parse(&source).steps.len(), 1);
    }

    #[test]
    fn a_step_with_lines_cannot_silently_become_a_branch() {
        let (source, fork) = add_step(SMALL, Kind::Parallel, 100., 100.).unwrap();
        // `a` leads to `b`, and keeps doing so.
        let error = connect(&source, &fork, EdgeKind::Branch, "a").unwrap_err();
        assert!(error.contains("already leads somewhere"), "{error}");
    }

    #[test]
    fn a_shared_branch_leaves_the_parallel_step_that_was_meant() {
        let source = "name='x'\nstart='p'\n[steps.p]\ntype='parallel'\nbranches=['s']\nnext='x1'\n\
            [steps.q]\ntype='parallel'\nbranches=['s']\nnext='x2'\n\
            [steps.s]\ntype='agent'\nagent='grok'\nprompt='hi'\n\
            [steps.x1]\ntype='approval'\nmessage='a'\n[steps.x2]\ntype='approval'\nmessage='b'\n";
        let line = Edge {
            from: "s".into(),
            to: "x2".into(),
            kind: EdgeKind::Next,
        };
        let flow = parse(&disconnect(source, &line).unwrap());
        assert!(has(&flow, "s", EdgeKind::Next, "x1"));
        assert!(!has(&flow, "s", EdgeKind::Next, "x2"));
    }

    #[test]
    fn lines_drawn_as_one_are_removed_together() {
        let source = "name='x'\nstart='p'\n[steps.p]\ntype='parallel'\nbranches=['s']\nnext='x1'\n\
            [steps.q]\ntype='parallel'\nbranches=['s']\nnext='x1'\n\
            [steps.s]\ntype='agent'\nagent='grok'\nprompt='hi'\n\
            [steps.x1]\ntype='approval'\nmessage='a'\n";
        let line = Edge {
            from: "s".into(),
            to: "x1".into(),
            kind: EdgeKind::Next,
        };
        let flow = parse(&disconnect(source, &line).unwrap());
        assert!(!has(&flow, "s", EdgeKind::Next, "x1"));
    }

    #[test]
    fn a_line_that_changed_is_not_removed() {
        let (source, fork) = add_step(SMALL, Kind::Choice, 200., 200.).unwrap();
        let picked = Edge {
            from: "a".into(),
            to: "b".into(),
            kind: EdgeKind::Next,
        };
        // Meanwhile `a` was pointed at the choice.
        let source = connect(&source, "a", EdgeKind::Next, &fork).unwrap();
        assert!(disconnect(&source, &picked).is_err());
        assert!(has(&parse(&source), "a", EdgeKind::Next, &fork));
    }

    #[test]
    fn removing_a_step_ends_the_lines_to_it() {
        let source = format!(
            "{SMALL}\n[steps.c]\ntype = 'choice'\ndefault = 'b'\n\
             when = [{{ if = 'a.ok', next = 'b' }}]\n"
        );
        let (source, ask) = add_step(&source, Kind::Approval, 0., 400.).unwrap();
        let source = connect(&source, &ask, EdgeKind::Next, "b").unwrap();
        // Nothing reads `b`, so it can go. The lines that led to it end the run instead.
        let source = remove_step(&source, "b").unwrap();
        let flow = parse(&source);
        assert!(!flow.steps.contains_key("b"));
        assert!(!flow.layout.contains_key("b"));
        assert!(has(&flow, "a", EdgeKind::Next, END));
        assert!(has(&flow, "c", EdgeKind::Else, END));
        assert!(has(&flow, "c", EdgeKind::If(0), END));
        assert!(has(&flow, &ask, EdgeKind::Next, END));
        // `a` is read by `c`, and by `b` in the first file.
        assert!(remove_step(&source, "a").is_err());
        assert!(remove_step(SMALL, "a").is_err());
        let source = remove_step(&remove_step(&source, "c").unwrap(), "a").unwrap();
        // The start moves on to a step that is left.
        assert_eq!(parse(&source).start, ask);
        assert!(remove_step(&source, &ask).is_err());
    }

    #[test]
    fn a_parallel_step_goes_with_its_last_branch() {
        let (source, fork) = add_step(SMALL, Kind::Parallel, 100., 100.).unwrap();
        let flow = parse(&source);
        let Step::Parallel(p) = &flow.steps[&fork] else {
            panic!()
        };
        let mut source = source.clone();
        for branch in p.branches.clone() {
            source = remove_step(&source, &branch).unwrap();
        }
        assert!(!parse(&source).steps.contains_key(&fork));
    }

    #[test]
    fn places_stay_where_they_were_put() {
        for (name, starter) in STARTER_FLOWS {
            let source = place_all(starter).unwrap();
            let flow = parse(&source);
            assert!(flow.is_placed(), "{name}");
            // Placing again changes nothing.
            assert_eq!(place_all(&source).unwrap(), source, "{name}");
            let again = layout(&flow);
            assert_eq!(again.nodes.len(), flow.steps.len() + 1, "{name}");
            for (i, (a, ra)) in again.nodes.iter().enumerate() {
                for (b, rb) in &again.nodes[i + 1..] {
                    let apart = ra.x + ra.w <= rb.x
                        || rb.x + rb.w <= ra.x
                        || ra.y + ra.h <= rb.y
                        || rb.y + rb.h <= ra.y;
                    assert!(apart, "{name}: {a} overlaps {b}");
                }
            }
            assert!(!again.ports.is_empty());
            assert!(parse(&tidy(&source).unwrap()).is_placed());
        }

        let moved = move_step(SMALL, "b", 400.4, 90.).unwrap();
        let flow = parse(&moved);
        assert_eq!(flow.layout["b"], crate::flow::Position { x: 400., y: 90. });
        // A step that was written by hand later is placed below the others.
        let extra = format!("{moved}\n[steps.c]\ntype = 'approval'\nmessage = 'ok?'\n");
        let flow = parse(&place_all(&extra).unwrap());
        assert!(flow.layout["c"].y > flow.layout["b"].y);
        assert!(move_step(SMALL, "zzz", 0., 0.).is_err());
    }

    #[test]
    fn steps_go_anywhere_and_leave_the_rest_alone() {
        let first = parse(&place_all(SMALL).unwrap());
        let moved = move_step(SMALL, "a", -300., -120.).unwrap();
        let flow = parse(&moved);
        assert_eq!((flow.layout["a"].x, flow.layout["a"].y), (-300., -120.));
        for other in ["b", END] {
            assert_eq!(flow.layout[other], first.layout[other], "{other}");
        }
        let end = parse(&move_step(&moved, END, -500., -400.).unwrap());
        assert_eq!(end.layout[END].x, -500.);

        // While building, everything is where the file says. Elsewhere it starts at the margin.
        let rect = |l: &crate::layout::Layout, id: &str| {
            l.nodes.iter().find(|(name, _)| name == id).unwrap().1
        };
        assert_eq!(rect(&placed(&flow), "a").x, -300.);
        let shown = layout(&flow);
        assert!(shown.nodes.iter().all(|(_, r)| r.x >= 0. && r.y >= 0.));
        let right = shown.nodes.iter().map(|(_, r)| r.x + r.w);
        assert!(right.fold(0., f32::max) <= shown.width);
    }

    #[test]
    fn a_line_to_a_step_beside_goes_there_directly() {
        let beside = move_step(SMALL, "b", 900., 0.).unwrap();
        let above = move_step(&move_step(SMALL, "a", 0., 500.).unwrap(), "b", 0., 0.).unwrap();
        let line = |source: &str| {
            let edges = placed(&parse(source)).edges;
            edges.into_iter().find(|e| e.edge.to == "b").unwrap()
        };
        assert_eq!((line(&beside).back, line(&beside).points.len()), (false, 2));
        // Leaves from below and comes in from above.
        let around = line(&above);
        assert!(around.back);
        assert!(around.points[1].1 > around.points[0].1);
        let last = around.points.len() - 1;
        assert!(around.points[last - 1].1 < around.points[last].1);
    }

    #[test]
    fn words_and_access_change_in_place() {
        let source = set_field(SMALL, "a", "prompt", "one\ntwo \"\"\" \\ end").unwrap();
        let Step::Agent(a) = &parse(&source).steps["a"] else {
            panic!()
        };
        assert_eq!(a.prompt, "one\ntwo \"\"\" \\ end");
        let source = set_field(&source, "a", "access", "edit").unwrap();
        assert!(source.contains("access = \"edit\""));
        let source = set_field(&source, "a", "access", "read").unwrap();
        assert!(!source.contains("access"));
        // A prompt that does not read is not saved.
        assert!(set_field(&source, "a", "prompt", "{{nobody.output}}").is_err());
        assert!(set_field(&source, "a", "next", "b").is_err());
        let source = set_start(&source, "b").unwrap();
        assert_eq!(parse(&source).start, "b");
    }

    #[test]
    fn conditions_are_added_to_choices() {
        let (source, fork) = add_step(SMALL, Kind::Choice, 200., 200.).unwrap();
        let source = add_condition(&source, &fork).unwrap();
        let flow = parse(&source);
        assert!(matches!(&flow.steps[&fork], Step::Choice(c) if c.when.len() == 2));
        assert_eq!(flow.steps[&fork].ports().len(), 3);
        assert!(add_condition(&source, "a").is_err());
        // Conditions that are written as tables work too.
        let starter = STARTER_FLOWS[1].1;
        assert!(parse(&add_condition(starter, "route").unwrap()).steps.len() > 3);
    }
}
