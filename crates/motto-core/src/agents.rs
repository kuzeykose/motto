//! Runs the Claude, ChatGPT (Codex) and Grok command line agents.
//!
//! Each CLI uses the sign-in it already has, so Motto never handles a key.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    ChatGpt,
    Grok,
}

impl AgentKind {
    pub const ALL: [AgentKind; 3] = [AgentKind::Claude, AgentKind::ChatGpt, AgentKind::Grok];

    pub fn id(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::ChatGpt => "chatgpt",
            AgentKind::Grok => "grok",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude",
            AgentKind::ChatGpt => "ChatGPT",
            AgentKind::Grok => "Grok",
        }
    }

    /// What the manager is told each agent is for.
    pub fn strengths(self) -> &'static str {
        match self {
            AgentKind::Claude => "writing, changing and reviewing code",
            AgentKind::ChatGpt => "web research, and generating images",
            AgentKind::Grok => "quick everyday questions, short drafts, current events",
        }
    }

    fn sign_in_hint(self) -> &'static str {
        match self {
            AgentKind::Claude => "run `claude` in a terminal and sign in",
            AgentKind::ChatGpt => "sign in to the ChatGPT app, or run `codex login`",
            AgentKind::Grok => "run `grok login` in a terminal",
        }
    }

    pub fn find(self) -> Option<PathBuf> {
        let (name, extra) = match self {
            AgentKind::Claude => ("claude", None),
            AgentKind::ChatGpt => (
                "codex",
                Some("/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex"),
            ),
            AgentKind::Grok => ("grok", None),
        };
        // An app opened from Finder gets a bare PATH, so look in the usual places too.
        let home = home();
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain([
                home.join(".local/bin"),
                home.join(".grok/bin"),
                "/opt/homebrew/bin".into(),
                "/usr/local/bin".into(),
            ])
            .map(|dir| dir.join(name))
            .chain(extra.map(PathBuf::from))
            .find(|path| path.is_file())
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

/// Where the app keeps what belongs to no project. `MOTTO_DATA` moves it, for trying things out.
pub fn data_dir() -> PathBuf {
    std::env::var_os("MOTTO_DATA").map_or_else(
        || home().join("Library/Application Support/Motto"),
        PathBuf::from,
    )
}

/// What an agent may do without anyone there to answer a permission prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Read the folder and search the web.
    #[default]
    Read,
    /// Also change files in the folder. Commands that the CLI considers part of
    /// that, or that your own CLI settings allow, can run too.
    Edit,
    /// Also run other commands, each checked by that vendor's automatic reviewer.
    Auto,
}

impl Access {
    pub fn label(self) -> &'static str {
        match self {
            Access::Read => "Read",
            Access::Edit => "Edit",
            Access::Auto => "Auto",
        }
    }
}

/// The PATH from your shell. An app opened from Finder does not have it, and
/// agents need it to find tools such as node.
pub(crate) static SHELL_PATH: LazyLock<Option<String>> = LazyLock::new(|| {
    if std::env::var("PATH").is_ok_and(|path| path != "/usr/bin:/bin:/usr/sbin:/sbin") {
        return None;
    }
    const MARK: &str = "__motto_path__";
    let shell = std::env::var("SHELL").unwrap_or("/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-ilc", &format!("echo; echo {MARK}$PATH")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let stdout = BufReader::new(child.stdout.take()?);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let path = stdout
            .lines()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix(MARK).map(str::to_owned));
        let _ = tx.send(path);
    });
    let path = rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    path
});

#[derive(Clone, Debug)]
pub struct Request {
    pub agent: AgentKind,
    pub prompt: String,
    pub folder: PathBuf,
    pub access: Access,
    pub model: Option<String>,
    /// Continues an earlier conversation.
    pub session: Option<String>,
}

/// What kind of thing an agent did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Did {
    Read,
    Edit,
    Run,
    Search,
    Web,
    Image,
    Other,
}

impl Did {
    /// From a tool's name. Claude and Grok name theirs differently.
    fn of(tool: &str) -> Self {
        let tool = tool.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| tool.contains(word));
        if has(&["todo", "plan", "skill"]) {
            Self::Other
        } else if has(&["web", "browse", "fetch"]) {
            Self::Web
        } else if has(&["edit", "write", "replace", "patch"]) {
            Self::Edit
        } else if has(&["grep", "glob", "search", "list", "find"]) || tool == "ls" {
            Self::Search
        } else if has(&["bash", "shell", "terminal", "run", "exec"]) {
            Self::Run
        } else if has(&["read", "open", "view"]) {
            Self::Read
        } else if has(&["image"]) {
            Self::Image
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    /// Something the agent did: a file, a command or a search. For `Did::Other`, the name of
    /// the tool comes first.
    Action { did: Did, detail: String },
    /// Something the agent said.
    Text(String),
    /// More of what it is saying right now. The whole of it follows as a `Text`.
    Partial(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub session: Option<String>,
    /// Images the agent made outside the project folder.
    pub files: Vec<PathBuf>,
}

pub trait Runner: Send + Sync {
    fn run(
        &self,
        request: &Request,
        cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Reply, String>;
}

/// The real agents.
pub struct CliRunner;

pub(crate) static RUNNING: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(Default::default);

/// Stops every agent that is still working. For when the app quits.
pub fn stop_all() {
    for &group in RUNNING.lock().unwrap().iter() {
        kill_group(group);
    }
}

pub(crate) fn kill_group(group: i32) {
    // Each agent leads its own process group, so this also ends what it started.
    unsafe { libc::killpg(group, libc::SIGTERM) };
}

fn arguments(request: &Request, prompt_file: &Path) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut add = |list: &[&str]| args.extend(list.iter().map(|s| s.to_string()));
    match request.agent {
        AgentKind::Claude => {
            add(&["-p", "--output-format", "stream-json", "--verbose"]);
            add(&["--include-partial-messages"]);
            match request.access {
                Access::Read => add(&[
                    "--permission-mode=dontAsk",
                    "--allowedTools=Read,Glob,Grep,WebSearch,WebFetch",
                    "--disallowedTools=Bash,Edit,Write,NotebookEdit",
                ]),
                Access::Edit => add(&[
                    "--permission-mode=acceptEdits",
                    "--allowedTools=WebSearch,WebFetch",
                ]),
                Access::Auto => add(&["--permission-mode=auto"]),
            }
            if let Some(model) = &request.model {
                add(&["--model", model]);
            }
            if let Some(session) = &request.session {
                add(&["--resume", session]);
            }
        }
        AgentKind::ChatGpt => {
            add(&[
                "exec",
                "--json",
                "--skip-git-repo-check",
                "-c",
                "web_search=live",
            ]);
            match request.access {
                Access::Read => add(&["-s", "read-only", "-c", "approval_policy=never"]),
                Access::Edit => add(&["-s", "workspace-write", "-c", "approval_policy=never"]),
                Access::Auto => add(&["--approve-for-me"]),
            }
            if let Some(model) = &request.model {
                add(&["--model", model]);
            }
            add(&["-C", &request.folder.to_string_lossy()]);
            if let Some(session) = &request.session {
                add(&["resume", session]);
            }
            add(&["-"]);
        }
        AgentKind::Grok => {
            add(&[
                "--output-format",
                "streaming-messages-json",
                "--include-partial-messages",
                "--no-auto-update",
            ]);
            add(&["--prompt-file", &prompt_file.to_string_lossy()]);
            match request.access {
                Access::Read => add(&[
                    "--sandbox=read-only",
                    "--permission-mode=dontAsk",
                    "--disallowed-tools=run_terminal_cmd,write,search_replace",
                    "--allow=WebSearch",
                    "--allow=WebFetch",
                ]),
                Access::Edit => add(&["--sandbox=workspace", "--permission-mode=acceptEdits"]),
                Access::Auto => add(&["--sandbox=workspace", "--permission-mode=auto"]),
            }
            if let Some(model) = &request.model {
                add(&["--model", model]);
            }
            if let Some(session) = &request.session {
                add(&["--resume", session]);
            }
        }
    }
    args
}

/// Deletes the prompt when the agent is done with it.
struct PromptFile(PathBuf);

impl PromptFile {
    fn new(prompt: &str) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("motto-{}-{n}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(prompt.as_bytes())?;
        Ok(Self(path))
    }
}

impl Drop for PromptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Runner for CliRunner {
    fn run(
        &self,
        request: &Request,
        cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Reply, String> {
        let agent = request.agent;
        let program = agent
            .find()
            .ok_or_else(|| format!("The {} command line agent is not installed.", agent.label()))?;
        let prompt_file = PromptFile::new(&request.prompt).map_err(|e| e.to_string())?;
        let begun = std::time::SystemTime::now();
        let mut command = Command::new(&program);
        if let Some(path) = &*SHELL_PATH {
            command.env("PATH", path);
        }
        let mut child = command
            .args(arguments(request, &prompt_file.0))
            .current_dir(&request.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
        let group = child.id() as i32;
        RUNNING.lock().unwrap().insert(group);

        let mut stdin = child.stdin.take().unwrap();
        let prompt = match agent {
            AgentKind::Grok => String::new(),
            _ => request.prompt.clone(),
        };
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let errors = Arc::new(Mutex::new(String::new()));
        let errors_in = errors.clone();
        std::thread::spawn(move || {
            for line in stderr.lines().map_while(Result::ok) {
                let mut errors = errors_in.lock().unwrap();
                if errors.len() < 8_000 {
                    errors.push_str(&line);
                    errors.push('\n');
                }
            }
        });
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        let mut parser = Parser::new(agent);
        let mut stopped = false;
        loop {
            if !stopped && cancelled() {
                stopped = true;
                kill_group(group);
            }
            match lines.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    if let Ok(value) = serde_json::from_str(&line) {
                        parser.read(&value, on_progress);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                // Something the agent left running can hold stdout open after it exits.
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                }
            }
        }
        let status = child.wait();
        RUNNING.lock().unwrap().remove(&group);
        if stopped {
            return Err(crate::engine::STOPPED.into());
        }
        let succeeded = status.is_ok_and(|s| s.success());
        if let Some(error) = parser.error.take() {
            return Err(explain(agent, &error));
        }
        if !succeeded {
            let errors = errors.lock().unwrap();
            return Err(explain(agent, errors.trim()));
        }
        let mut reply = parser.reply;
        if agent == AgentKind::ChatGpt {
            reply.files = generated_images(reply.session.as_deref(), begun);
        }
        Ok(reply)
    }
}

pub(crate) fn explain(agent: AgentKind, error: &str) -> String {
    let lower = error.to_lowercase();
    let signed_out = [
        "not signed in",
        "not logged in",
        "please run /login",
        "401 unauthorized",
        "authentication required",
    ];
    if signed_out.iter().any(|s| lower.contains(s)) {
        format!(
            "{} is not signed in: {}.",
            agent.label(),
            agent.sign_in_hint()
        )
    } else if error.is_empty() {
        format!("{} stopped without an answer.", agent.label())
    } else {
        error.to_owned()
    }
}

/// Codex keeps generated images in its own folder, one per conversation. A conversation
/// that goes on still has the images of its earlier turns, so only new ones count.
fn generated_images(session: Option<&str>, since: std::time::SystemTime) -> Vec<PathBuf> {
    let Some(session) = session.filter(|s| crate::expr::is_ident(s)) else {
        return vec![];
    };
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home().join(".codex"), PathBuf::from);
    let Ok(entries) = std::fs::read_dir(codex.join("generated_images").join(session)) else {
        return vec![];
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let changed = p.metadata().and_then(|m| m.modified());
            changed.is_ok_and(|time| time >= since)
        })
        .collect();
    files.sort_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
    files
}

struct Parser {
    agent: AgentKind,
    reply: Reply,
    error: Option<String>,
}

impl Parser {
    fn new(agent: AgentKind) -> Self {
        Self {
            agent,
            reply: Reply::default(),
            error: None,
        }
    }

    fn read(&mut self, line: &Value, on_progress: &mut dyn FnMut(Progress)) {
        match self.agent {
            AgentKind::ChatGpt => self.read_codex(line, on_progress),
            // Grok can write the same format as Claude.
            AgentKind::Claude | AgentKind::Grok => self.read_messages(line, on_progress),
        }
    }

    fn read_messages(&mut self, line: &Value, on_progress: &mut dyn FnMut(Progress)) {
        if let Some(id) = line["session_id"].as_str().filter(|id| !id.is_empty()) {
            self.reply.session = Some(id.into());
        }
        match line["type"].as_str() {
            Some("stream_event") if line["parent_tool_use_id"].is_null() => {
                let delta = &line["event"]["delta"];
                if delta["type"] == "text_delta"
                    && let Some(text) = delta["text"].as_str().filter(|text| !text.is_empty())
                {
                    on_progress(Progress::Partial(text.into()));
                }
            }
            // Messages from a subagent carry the id of the tool call that started it.
            Some("assistant") if line["parent_tool_use_id"].is_null() => {
                for block in line["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let text = block["text"].as_str().unwrap_or_default().trim();
                            if !text.is_empty() {
                                self.reply.text = text.into();
                                on_progress(Progress::Text(text.into()));
                            }
                        }
                        Some("tool_use" | "server_tool_use") => {
                            let name = block["name"].as_str().unwrap_or("tool");
                            on_progress(action(Did::of(name), name, &block["input"]));
                        }
                        _ => {}
                    }
                }
            }
            Some("result") => {
                let text = line["result"].as_str().unwrap_or_default();
                if line["is_error"] == true {
                    let details: Vec<_> = line["errors"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    self.error = Some(if details.is_empty() {
                        text.to_owned()
                    } else {
                        details.join("\n")
                    });
                } else {
                    self.error = None;
                    if !text.is_empty() {
                        self.reply.text = text.into();
                    }
                }
            }
            _ => {}
        }
    }

    fn read_codex(&mut self, line: &Value, on_progress: &mut dyn FnMut(Progress)) {
        let item = &line["item"];
        let kind = item["type"].as_str().unwrap_or_default();
        match (line["type"].as_str().unwrap_or_default(), kind) {
            ("thread.started", _) => {
                self.reply.session = line["thread_id"].as_str().map(Into::into);
            }
            ("turn.completed", _) => self.error = None,
            ("turn.failed" | "error", _) => {
                let message = line["error"]["message"]
                    .as_str()
                    .or(line["message"].as_str());
                self.error = Some(message.unwrap_or("The turn failed.").into());
            }
            ("item.completed", "agent_message") => {
                let text = item["text"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    self.reply.text = text.into();
                    on_progress(Progress::Text(text.into()));
                }
            }
            ("item.started", "command_execution") => {
                on_progress(action(Did::Run, "", item));
            }
            ("item.completed", "web_search") => {
                on_progress(action(Did::Web, "", item));
            }
            ("item.started", "tool_call") if item["tool"] == "image_generation" => {
                on_progress(Progress::Action {
                    did: Did::Image,
                    detail: String::new(),
                });
            }
            ("item.completed", "file_change") => {
                let changes = item["changes"].as_array().into_iter().flatten();
                let mut paths = changes.filter_map(|c| c["path"].as_str()).peekable();
                if paths.peek().is_none() {
                    on_progress(action(Did::Edit, "", item));
                }
                for path in paths {
                    on_progress(Progress::Action {
                        did: Did::Edit,
                        detail: path.into(),
                    });
                }
            }
            _ => {}
        }
    }
}

/// Codex runs commands through a shell. Only the command itself says anything.
fn bare(command: &str) -> &str {
    let inner = command
        .split_once(" -lc ")
        .filter(|(shell, _)| shell.ends_with("sh"))
        .map_or(command, |(_, inner)| inner);
    ['\'', '"']
        .iter()
        .find_map(|&quote| inner.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(inner)
}

fn action(did: Did, name: &str, input: &Value) -> Progress {
    let detail = [
        "command",
        "file_path",
        "query",
        "pattern",
        "url",
        "path",
        "description",
    ]
    .iter()
    .find_map(|key| input[key].as_str())
    .unwrap_or_default();
    let detail: String = bare(detail)
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        // The way to the project comes off later, and what is left gets shorter then.
        .take(1000)
        .collect();
    let detail = match did {
        Did::Other => format!("{name} {detail}").trim_end().to_owned(),
        _ => detail,
    };
    Progress::Action { did, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(agent: AgentKind, lines: &str) -> (Parser, Vec<Progress>) {
        let mut parser = Parser::new(agent);
        let mut progress = vec![];
        for line in lines.lines() {
            parser.read(&serde_json::from_str(line).unwrap(), &mut |p| {
                progress.push(p)
            });
        }
        (parser, progress)
    }

    fn did(did: Did, detail: &str) -> Progress {
        let detail = detail.into();
        Progress::Action { did, detail }
    }

    #[test]
    fn tells_what_tools_do() {
        for (tool, kind) in [
            ("Read", Did::Read),
            ("MultiEdit", Did::Edit),
            ("Write", Did::Edit),
            ("Bash", Did::Run),
            ("Grep", Did::Search),
            ("WebSearch", Did::Web),
            ("TodoWrite", Did::Other),
            ("run_terminal_cmd", Did::Run),
        ] {
            assert_eq!(Did::of(tool), kind, "{tool}");
        }
        assert_eq!(bare("/bin/zsh -lc 'cargo test'"), "cargo test");
        assert_eq!(bare("cargo test"), "cargo test");
    }

    #[test]
    fn codex_work() {
        let (_, progress) = read(
            AgentKind::ChatGpt,
            r#"{"type":"item.started","item":{"type":"command_execution","command":"/bin/zsh -lc 'rg foo'"}}
{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"/p/a.rs","kind":"update"},{"path":"/p/b.rs","kind":"add"}]}}"#,
        );
        let expected = [
            did(Did::Run, "rg foo"),
            did(Did::Edit, "/p/a.rs"),
            did(Did::Edit, "/p/b.rs"),
        ];
        assert_eq!(progress, expected);
    }

    // The lines below were recorded from the real CLIs and shortened.
    #[test]
    fn codex_output() {
        let (parser, progress) = read(
            AgentKind::ChatGpt,
            r#"{"type":"thread.started","thread_id":"01a2"}
{"type":"item.started","item":{"id":"item_1","type":"web_search","query":"","action":{"type":"other"}}}
{"type":"item.completed","item":{"id":"item_1","type":"web_search","query":"latest rust"}}
{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"On it.","phase":"commentary"}}
{"type":"item.started","item":{"id":"item_2","type":"tool_call","tool":"image_generation"}}
{"type":"item.completed","item":{"id":"item_5","type":"agent_message","text":"Done","phase":"final_answer"}}
{"type":"turn.completed","usage":{"input_tokens":1}}"#,
        );
        assert_eq!(parser.reply.text, "Done");
        assert_eq!(parser.reply.session.as_deref(), Some("01a2"));
        assert_eq!(progress.len(), 4);
        assert_eq!(progress[0], did(Did::Web, "latest rust"));
    }

    #[test]
    fn claude_output() {
        let (parser, progress) = read(
            AgentKind::Claude,
            r#"{"type":"system","subtype":"init","session_id":"05fc"}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"/a.rs"}}]},"parent_tool_use_id":null}
{"type":"assistant","message":{"content":[{"type":"text","text":"PONG"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"PONG","session_id":"05fc"}"#,
        );
        assert_eq!(parser.reply.text, "PONG");
        assert_eq!(parser.reply.session.as_deref(), Some("05fc"));
        assert_eq!(progress[0], did(Did::Read, "/a.rs"));
    }

    #[test]
    fn text_comes_in_pieces() {
        let (parser, progress) = read(
            AgentKind::Claude,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"content":[]}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"PO"}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"NG"}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"a helper"}},"parent_tool_use_id":"toolu_1"}
{"type":"assistant","message":{"content":[{"type":"text","text":"PONG"}]},"parent_tool_use_id":null}"#,
        );
        assert_eq!(parser.reply.text, "PONG");
        let partial = |text: &str| Progress::Partial(text.into());
        let expected = [partial("PO"), partial("NG"), Progress::Text("PONG".into())];
        assert_eq!(progress, expected);
    }

    #[test]
    fn grok_signed_out() {
        let (parser, _) = read(
            AgentKind::Grok,
            r#"{"type":"system","subtype":"init","session_id":""}
{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["Not signed in. To authenticate without a browser, run:\n  grok login --device-code"]}"#,
        );
        assert_eq!(parser.reply.session, None);
        let error = explain(AgentKind::Grok, &parser.error.unwrap());
        assert_eq!(
            error,
            "Grok is not signed in: run `grok login` in a terminal."
        );
    }
}
