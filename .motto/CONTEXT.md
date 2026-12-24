# Motto

A native macOS app (Rust, GPUI 0.3, gpui-component 1.1) that runs Claude, ChatGPT and Grok in one
project folder, with flows that decide which agent goes next. README.md explains the flow format.

## Code

- `crates/motto-core`: all logic, no UI. `engine.rs` runs flows and writes `.motto/runs/<id>/`,
  `flow.rs` is the file format, `layout.rs` places the diagram, `agents.rs` runs the CLIs,
  `project.rs` is the folder, `projects.rs` the list of them.
- `crates/motto`: the GPUI app. `flows.rs` holds a project's flows and runs, with
  `flows/thread.rs` the conversation and `flows/panel.rs` the side panel. `diagram.rs` draws
  a flow, `usage.rs` the usage dropdown, `app.rs` the window and sidebar, `ui.rs` shared pieces.
- GPUI sources are in `~/.cargo/registry/src/*/gpui-0.3.0` and `gpui-component-1.1.0`. This version is
  newer than most examples, so check signatures there instead of guessing.

## Rules

- Logic that can be tested goes in motto-core, with tests that use the fake runner, never real agents.
- Reuse what is there (`ui.rs`, `Entry`, `Trail`, `diagram`) before adding something new.
- Small, plain code. No new dependencies without a strong reason. Short, plain words in the UI.
- Never block the UI thread on slow work.
- Before you say you are done: `cargo fmt --all`, `cargo clippy --workspace --all-targets`,
  `cargo test -p motto-core` and `cargo build -p motto` must all pass.
- Do not commit, do not run `script/bundle`, and do not start, stop or replace the Motto app: it is
  running you. Do not change `.motto/`.
