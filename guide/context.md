# Instructions, skills and memory

This page covers the instruction files the agent reads, the skills it can run, and the memory notes it keeps across sessions.

## Instructions

- Each folder from the repository root down to the working folder contributes its `AGENTS.md`, or its `CLAUDE.md` if it has no `AGENTS.md` (outside a repository, only the working folder's own).
- The global file is `~/.codezal/AGENTS.md`, or `~/.claude/CLAUDE.md` without one.
- When the agent reads a file in a subfolder, that subfolder's instruction file comes with the result, once per session.

## Skills

Skills are folders with a `SKILL.md` (YAML front matter with `name` and `description`).

Where they live:

- `.agents/skills/` or `.claude/skills/` in any folder from the working folder up to the repository root.
- `~/.codezal/skills/`, `~/.agents/skills/` and `~/.claude/skills/`.

The nearest wins when names clash.

How they are used:

- The model sees their names and descriptions and reads one when a task calls for it.
- `/skill:<name> <request>` runs one directly.
- `disable-model-invocation: true` keeps a skill for that use only.
- A skill named in `"off"` of `~/.codezal/skills.json` stays on disk but is neither offered nor run.

## Memory

The agent keeps what it learns about you and your projects across sessions as Markdown notes.

### Where notes are kept

| Folder | Holds |
| --- | --- |
| `~/.codezal/memory/global/` | everything |
| `~/.codezal/memory/projects/<project>/` | the repository a session works in (its folder outside one) |

### What a note looks like

- A note has front matter (`name`, `description`, `type`: `user`, `feedback`, `project` or `reference`) and the fact as its body.
- Each folder's `MEMORY.md` lists the notes, one line each.

### How the model uses them

- Every session's system prompt says where the folders are and holds both `MEMORY.md` files (8 KB of each at most), so the model reads a note when it is relevant and saves one when you tell it something worth keeping or ask it to remember.
- It saves with `write` and `edit`, so the mode decides as for any file outside the project: plan mode refuses, `ask` asks each time.
- The notes are plain files to read, change or delete.
- `"memory": false` in `config.json` leaves all of it out of the prompt.
