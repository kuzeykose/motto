# How projects work in Claude Code, Grok Build and ChatGPT

Researched 23 December 2026 from each vendor's own docs, plus the command line tools
installed on this Mac: Claude Code 2.1.345, Grok Build TUI 1.0.62 and codex-cli 0.179.0.
The cloud products were read about, not tried.

## Two different things are called "project"

1. **A folder.** The command line tools treat the folder you start in as the project.
   Saved conversations and instruction files hang off it. Motto works this way today.
2. **A coordinator.** Claude Code Projects and Grok Build Projects are one long
   conversation with an agent that hands work to other agents, mostly in the cloud.

ChatGPT has the folder kind, plus a third: a shared shelf of chats, files and
instructions. Its docs describe no coordinator for projects.

## Claude Code

**Projects** (public beta; rolling out gradually on Pro, Max and Ultra) [1]
- You write in one project conversation. Claude acts as coordinator and starts a
  "thread" per task, or passes the message to a thread already on that area.
- Each thread is a full session with its own context. Cloud threads work on their own
  branch and can open a pull request. A thread can run on your computer if you ask.
- An Overview pane groups threads: Ready for review, Waiting on you, Working, Landing,
  Idle, Resolved.
- Standing context has three parts: instructions (up to 16,000 characters, sent to every
  new thread), memory (files Claude keeps; cloud threads read `MEMORY.md` at the start),
  and repositories, files and environment.
- Also: scheduled tasks, usage per thread, pause, archive, a model for the coordinator
  and another for threads, and messages between projects (Pro, Max and Ultra).
- Limits: one user per project, not in the terminal, GitHub.com only for code, and all
  workers are Claude sessions [2].

**On your computer** [3][4]
- Sessions are saved per folder and can be continued, resumed or forked.
- `CLAUDE.md` holds what you write. Auto memory holds what Claude learns, per repository.
- `AGENTS.md` is read when there is no `CLAUDE.md` in or above the folder. Some sessions
  cannot read it directly.

## Grok Build

**Projects** (in the Agents Window; Premium and higher, Teams, Enterprise) [5]
- The coordinator never writes code. It plans, delegates to agents in parallel, and
  brings work back for you to check. It runs in the cloud and can start a local agent.
- Agents share a synced set of files. The quick guide describes `preferences.md`,
  `notes.md` (in progress, queued, done), `workflows/` and `principles/` [6].
- Subscriptions let it act on Slack messages, pull requests, CI or a schedule.
- Teams can share a project. Each person has their own coordinator; the task board and
  the context are shared.

**In the terminal** (installed guide, `~/.grok/docs/user-guide`)
- Sessions are saved per folder, with resume, fork, worktrees, and a dashboard that
  groups sessions by state.
- Reads both `AGENTS.md` and `CLAUDE.md`, once the folder is trusted.
- Memory is experimental and off by default. It has global and per-repository notes.

## ChatGPT and Codex

**ChatGPT projects** [7][8]
- Chats, sources and project instructions. Instructions override your global ones.
- Files per project: 5 on Free, 25 on Go and Plus, 40 on Pro and above.
- Memory is either default or project-only. Shared projects are always project-only.
- No direct access to a folder on your computer.

**Local projects** (desktop app) [8]
- One or more folders, one of them primary. Codex finds `AGENTS.md`, skills and config
  only in the primary folder.
- Pin, rename, search and archive for chats.
- Each chat runs locally, in a worktree, or in the cloud [9]. "Handoff" moves a chat and
  its code between your checkout and a worktree [10].
- Scheduled tasks can run in a project folder or a worktree, and report to a
  "Scheduled" inbox. The computer must be on and the app running [11].
- Codex memories are off by default and kept per machine [12].

## Compared with Motto

| | Claude Projects | Grok Projects | ChatGPT local projects | Motto today |
|---|---|---|---|---|
| Main unit | Coordinator conversation | Coordinator conversation | Folder with chats | Folder with flows and runs |
| Who decides what is next | Claude | The coordinator | You | Your flow, or a manager step |
| Works across vendors | No | Not described | Not described | **Yes** |
| Visible, editable flow | Not described | Not described | Not described | **Yes** |
| Continue a conversation | Yes | Yes | Yes | No, each message is a new run |
| Several jobs at once | Yes | Yes | Yes | One run per project |
| Shared instructions | Yes | Yes | `AGENTS.md` | `CONTEXT.md` and per-flow context |
| Memory agents add to | Yes | Yes | Optional | Only a log of past runs |
| Separate copies of the code | Cloud branches | Cloud machines | Worktrees | No |
| Schedules | Yes | Yes | Yes | No |
| "Needs you" list | Yes | Task board | Scheduled inbox | Status dots |
| Search and archive | Archive | Search | Both | No |

## Features to pick from, best first

1. **Continue a run.** A follow-up goes to the same conversation, and each agent
   remembers its part. All three command line tools can resume by session id. Motto's
   runner already accepts one, but only uses it inside a run and never saves it.
   Size: medium. Items 2 and 6 are much weaker without it.
2. **Project coordinator.** One always-open conversation per project that picks a flow or
   an agent for each message. Claude and Grok both settled on this shape; Motto's version
   could hand work to all three vendors. Size: large. Needs 1 and 4.
3. **Project memory.** Agents propose facts worth keeping, you approve them, and every
   agent gets them next time. Size: small to medium.
4. **Parallel runs in worktrees.** Several runs per project, each on its own copy of the
   code, with a review step before merging. Git projects only. Size: large.
5. **"Needs you" list and notifications.** Runs waiting for approval, failed or finished,
   across all projects. Size: small.
6. **Schedules.** Run a flow every morning, while Motto is open. Size: medium.
7. **Search, pin, rename, archive.** Size: small.

## Sources

1. https://code.claude.com/docs/en/claude-projects
2. https://code.claude.com/docs/en/agents
3. https://code.claude.com/docs/en/sessions
4. https://code.claude.com/docs/en/memory
5. https://docs.grok.com/build/agents-window/agent/projects
6. https://docs.grok.com/build/agents-window/help/ai-features/projects
7. https://help.openai.com/en/articles/10169521-projects-in-chatgpt
8. https://learn.chatgpt.com/docs/projects
9. https://learn.chatgpt.com/docs/environments/modes
10. https://learn.chatgpt.com/docs/environments/git-worktrees
11. https://learn.chatgpt.com/docs/automations
12. https://learn.chatgpt.com/docs/customization/memories
