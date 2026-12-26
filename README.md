# Motto

A native macOS app (Rust and [GPUI](https://gpui.rs)) that runs Claude, ChatGPT and Grok
together in each of your project folders, and lets you write flows that decide which agent
goes next.

## Run it

```bash
./script/bundle && open dist/Motto.app
```

Motto drives the command line agents you already have, with the sign-ins they already have. It never sees a key.

| Agent | Uses | Sign in with |
| --- | --- | --- |
| Claude | `claude` | `claude` |
| ChatGPT | `codex`, from your PATH or inside ChatGPT.app | the ChatGPT app, or `codex login` |
| Grok | `grok` | `grok login` |

## Projects

A project is any folder. The sidebar lists the ones you have opened, and the folder icon next to
**Projects** adds another. Click a project to see its main page: a box to start a chat, its chats
and how each one stands, its diagrams, and its shared context.

A project can have many chats, and several can work at the same time. A chat keeps going while you
look at something else, and the dot next to its name turns yellow when it needs your answer. Claude's
smallest model names each new chat from its first message. Without Claude, the list shows the message.

**Tabs** in the header hold chats, diagrams, worktrees, a project's main page or its shared context,
from any project. A click opens something in the tab you are on. ⌘-click it, or press **Open in new
tab** in a chat's menu, to give it its own. Nothing is open twice: what has a tab already is shown
there. Closing a tab does not stop its chat. The light in a tab says that its chat works, waits for
you or has ended. A message you did not send yet stays in its tab until Motto closes, and the tabs
themselves come back after a restart.

| | |
| --- | --- |
| ⌘T | New tab with an empty chat |
| ⌘W, or a middle click | Close the tab |
| ⇧⌘T | Bring back the tab you closed last |
| ⌃Tab, ⌃⇧Tab, or ⇧⌘] and ⇧⌘[ | Next and previous tab |
| ⌘1 to ⌘8, ⌘9 | That tab, and the last one |

Drag a tab to move it. Right-click one to close the others, or those to its right.

Right-click a chat in the sidebar for everything else. While the menu is open, the letter at the end
of a line does the same as pressing it.

- **Open in new tab** (T) shows the chat next to what you have open.
- **Open in** opens the folder the chat works in, its worktree or the project, in Finder, a terminal
  or an editor. It lists the ones you have.
- **Pin** (P) keeps the chat at the top.
- **Mark as unread** (U) puts it under **Needs you** until you open it.
- **Rename** (R) lets you write a name. An empty one goes back to the first message.
- **Move** gives the chat to another project of the list. Its next message works on that project's
  files. A chat whose worktree has work that is not in the project yet stays until you bring that in.
  What it changed before stays changed, and can no longer be undone from the chat.
- **Fork** (F) makes a second chat that starts where this one is. If the chat has a worktree, the new
  one gets its own, with the same files. The agents read what was said before.
- **More** copies the whole chat as Markdown, its folder or its branch, and shows its saved files.
- **Archive** (A) takes the chat off the list. **Archived**, below the chats, shows the ones you put
  away. A right click there brings one back, and so does writing in it.
- **Delete** (⌫) asks first, and tells you when the chat's worktree has work that is only there. The
  chat goes to the Trash and its worktree is removed. A branch with commits of its own stays.

A chat that is still working can only be pinned, renamed, opened and copied.

**Needs you**, at the top of the sidebar, lists the chats of all open projects that wait for your
answer, and the ones that finished or failed while you looked at something else. Opening a chat takes
it off the list. When another app is in front, you also get a Mac notification, with only the chat's
name and how it stands. Press it to open the chat. macOS asks once if Motto may send them, and
System Settings > Notifications can change it later.

A chat reads like a conversation: your request, the work, and the answer. Text appears while an agent
writes it. Claude and Grok send it in pieces; ChatGPT's command line sends whole messages, so those
flow in once each is done. Between texts, a quiet line says what the agent does now, and then sums it
up, such as `Read 3 files, ran 1 command`. Press it to see each of them. When the diagram is done,
the work folds into one line, such as `Worked for 14s`, and the answer stays.

The chat follows new text until you scroll up. The arrow above the message box goes back to the
latest. The button under an answer copies it.

When a message changed files, a card under the answer lists them with the lines added and removed.
Press **View changes**, or a file, to read the lines in the **Changes** tab. Motto compares the
folder before and after, with git but without touching the project's own repository. So whatever else
changes the folder at the same time, such as you or another chat, is counted too.

- **Undo** puts the files back as they were before the message, all of them on the card or one file in
  the **Changes** tab. **Redo** brings the changes back. Later edits to other lines are kept. When the
  same lines changed again since, nothing is written and Motto says which file is in the way. Agents
  hear what was undone with your next reply.
- **Comment** on a line by pressing it in the **Changes** tab. **Send comments** sends all of them as
  one reply.
- **Commit** shows up when the project has a git repository. It commits only the files on the card,
  as they are now, to the current branch. Claude's Haiku model suggests the message, and you can
  change it first. To push it, use the button above the message box.

Undo and commit wait until no chat is working in the same folder.

### Commit, push, pull request, merge

These controls sit around the message box:

- **Changes +12 −3** shows every file that is not committed, line by line. Untick what should stay out.
  Files that may hold passwords or keys, such as `.env`, start unticked and folded.
- The button next to it is always the most likely next step: **Commit & Push**, **Push**, **Pull**,
  **Create PR** or **Go to main**. The arrow has the others. One press is enough: Claude's Haiku model
  writes the commit message, unless you type one under **Changes**, and the pull request's text.
- **Commit & Create PR** on the main branch makes a new branch first.
- **#1 Ready** opens the branch's pull request in the side panel: its checks, its text, and **Merge**,
  which asks before it does anything.
- The **branch** under the box finds, opens and creates branches. A chat with its own worktree keeps its
  own branch, and so can have its own pull request.

Motto never forces a push. When both sides changed the same lines, nothing is changed and Motto names
the files. Branches and pushes use `git` with your own sign-in. Pull requests use GitHub's `gh` tool: run
`brew install gh` and `gh auth login` once.

### Worktrees

Press **Project folder** under the message box to start a chat in a **new worktree** instead: its own
copy of the project, on its own branch (`motto/...`), so chats that build at the same time stay out of
each other's way. It needs a git repository with at least one commit. The copy has everything that is
in the project, committed or not. Ignored files such as builds and `.env` come along too, and share
their disk space with the project until they change. Python environments (`.venv`) do not, because
they point back to the folder they were made in. Submodules start empty.

**Bring into project** puts the chat's work into the project folder, without committing it. Changes to
different lines are combined. When both changed the same lines, nothing is written, and **Let the agent
fix it** gives the chat both versions to combine.

The **Worktrees** page lists the worktrees of every project, also those Motto did not make: the chat
each one belongs to, work that is not in the project yet, its age, and the disk space it really takes.
**Remove finished** clears the ones whose chat is done and whose work is all in the project. Motto
remembers the files of a removed worktree, except ignored ones, and makes it again when you reply in
its chat. It never removes unsaved work in a worktree it did not make.

Worktrees are in the project's own `.motto/worktrees` folder, one folder per chat. Git ignores them, so
they never show up as changes. Finder hides `.motto`: press **Cmd + Shift + .** to see it, or press a
chat's branch name under the message box. Worktrees made by earlier versions stay in
`~/Library/Application Support/Motto/worktrees` until you remove them.
Reply to go on with it: the flow runs again with your reply, and each agent remembers its part.
An agent that missed something reads it first, so you can also send a reply to another flow.
The **History** tab lists every agent the chat called, by diagram: the model, how long it took, how
it went, and why the flow moved on. Press a call to read what was asked and answered.

Press **New chat** to start another. Type `@` or `#` in the message box to pick
the diagram that gets the message. Its name shows under the message box, and replies go to it too,
until you pick another or go back to **Auto**. A new chat always starts on **Auto**. The panel on the right shows the flow as a diagram, its file, and
its context.

**Auto** under the message box means that the `router` diagram decides who works. Press it to pick Claude,
ChatGPT or Grok, and one of their models, instead. The message then goes straight to that model,
which can read and change your files. You can switch at any point in a chat. Another model of the
same agent goes on with the same conversation, and another agent reads what was said first.

## The project folder

Opening a folder adds `.motto/` to it:

- `CONTEXT.md`: this project's shared context, which its agents read before each task. Edit it under
  the project in the sidebar.
- `flows/<flow>.toml`: diagrams that only this project has. One with the same name as a library
  diagram is used instead of it.
- `flows/<flow>.md`: the flow's own context, which only its agents read (optional)
- `runs/`: every answer, image and decision of each run (ignored by git)
- `journal.md`: one line per run, so later agents can find earlier work (ignored by git)
- `worktrees/`: the copies of the project that chats work in (ignored by git)

## Diagrams

**Diagrams** in the sidebar is a library that every project uses. A project uses the library's
diagram itself, not a copy, so one change reaches every project. Open a diagram to edit it, start a
run with it, or give a project its own copy to change. A diagram that only one project has can move
to the library.

Click an agent in any diagram to pick the agent and model it uses. The lists come from the agents'
own command line tools. **Default** leaves the choice to the tool's own settings. In the file this is:

```toml
agent = "claude"
model = "opus"
```

The library starts with three diagrams: **Manager**, **Router** and **Compare**. When a new version of
Motto improves one, yours is updated too, unless you changed or removed it.

The library is in `~/Library/Application Support/Motto/diagrams`. Removed diagrams are kept in its
`removed` folder.

### Build a diagram by dragging

The **Build** tab draws the diagram so that you can change it with the mouse. It is next to a chat, and
on the **Diagrams** page, where **New diagram** opens it. Looking at it changes nothing in the file.

- Drag **Agent**, **Manager**, **Choice**, **Parallel** or **Approval** from the top onto the
  diagram. Pressing one without dragging adds it in the middle. A parallel step comes with two agents
  to run.
- Drag a step, or **End**, anywhere. Drag the empty canvas or scroll to look around. **Center** goes
  back to the diagram, and **Tidy up** places the steps as the diagram would.
- To connect a step, drag a dot under it to another step, or click the dot and then the step. Letting
  go near a step is enough. A step has a dot for each way out: `next` and `error` for an agent, one
  for each condition and `else` for a choice, `branch`, `next` and `error` for a parallel step, `next`
  and `no` for an approval.
- Click a step to open its sheet at the side: its prompt, its model, what it may do, and where it
  leads to, which can be picked from a list. **Start here** moves where the run begins. **Delete
  step** takes it out, and sends the lines that led to it to the end. Click a line to remove it.
- The conditions of a choice are written in the **Edit** tab. **Add condition** gives it a new one.

Everything you do is written to the file, so the **Edit** tab shows it at once, and its comments stay.
A change that would make the file wrong, such as taking out a step that another still reads, is not
made, and the reason is shown. Where each step sits is saved in an optional `layout` table. When every
step has a place there, the diagram uses it. Without one, the diagram places the steps itself.

```toml
[layout]
triage = { x = 24, y = 24 }
route = { x = 24, y = 150 }
end = { x = 60, y = 400 }
```

## How a flow decides what is next

```mermaid
flowchart TD
    start([Request]) --> step[Run the step]
    step --> kind{Step type}
    kind -->|agent, manager, parallel| ok{Did it work?}
    ok -->|yes| next[Go to next]
    ok -->|no, has on_error| error[Go to on_error]
    ok -->|no| failed([Run fails])
    kind -->|choice| cond{First true if}
    cond -->|found| when[Go to its next]
    cond -->|none| default[Go to default]
    kind -->|approval| you{You}
    you -->|approve| next
    you -->|no| reject[Go to on_reject]
    next & error & when & default & reject --> more{Is it end?}
    more -->|no| step
    more -->|yes| done([Done])
```

A missing `next`, or `next = "end"`, finishes the run. `max_steps` (30 unless you set it) stops endless loops.

| Step type | What it does |
| --- | --- |
| `agent` | Gives one agent one task |
| `choice` | Takes the first `when` whose `if` is true, else `default` |
| `parallel` | Runs several agent steps at the same time |
| `manager` | One agent hands out work to the others, round by round |
| `approval` | Waits for you |

### Conditions

```toml
[steps.good_enough]
type = "choice"
when = [
  { if = "review.json.pass == true", next = "end" },
  { if = "code.runs < 3 and code.ok", next = "code" },
]
default = "ask_me"
```

Conditions and `{{templates}}` can use `input`, and for each step:

- `step.output`: its answer
- `step.json.*`: fields of the first JSON object in the answer
- `step.ok`: whether it worked
- `step.runs`: how many times it has run since your last message
- `step.files`: images it made

Operators: `==` `!=` `<` `<=` `>` `>=` `contains` `and` `or` `not` and parentheses.

### What agents remember

Each agent step and manager keeps its own conversation for the whole run, through loops and
replies. A manager's workers start fresh with every task. If a tool has deleted a conversation,
the agent starts a new one that reads what was said so far.

### Access

Nobody can answer permission prompts during a run, so each step says what its agent may do:

- `read` (default): read the folder and search the web
- `edit`: also change files in the folder
- `auto`: also run other commands, each checked by that vendor's automatic reviewer

Steps that write code need `auto`, because building and testing are commands. The `code` step of the
router and the manager's workers have it. The router's reviewer can only read, so it reports bugs and
does not count a missing build as one. When it finds bugs and the coder also says that something could
not run, Motto asks you with that reason instead of trying again.

Parallel steps share one folder, so do not let two of them edit the same files.

## Code

- `crates/motto-core`: flows, conditions, diagram layout, agent CLIs and the engine. No UI.
- `crates/motto`: the GPUI app.

```bash
cargo test -p motto-core
```

Run a flow without the app:

```bash
cargo run -p motto-core --bin motto-run -- <folder> <flow> "<request>" [run to reply to]
```
