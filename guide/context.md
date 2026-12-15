# Instructions, skills and memory

- **Instructions.** Each folder from the repository root down to the working folder contributes its `AGENTS.md`, or
  its `CLAUDE.md` if it has no `AGENTS.md` (outside a repository, only the working folder's own). The global file is
  `~/.codezal/AGENTS.md`, or `~/.claude/CLAUDE.md` without one. When the agent reads a file in a subfolder, that
  subfolder's instruction file comes with the result, once per session.
- **Skills** are folders with a `SKILL.md` (YAML front matter with `name` and `description`) under `.agents/skills/`
  or `.claude/skills/` in any folder from the working folder up to the repository root, and under
  `~/.codezal/skills/`, `~/.agents/skills/` and `~/.claude/skills/`; the nearest wins when names clash. The model
  sees their names and descriptions and reads one when a task calls for it. `/skill:<name> <request>` runs one
  directly; `disable-model-invocation: true` keeps a skill for that use only. A skill named in `"off"` of
  `~/.codezal/skills.json` stays on disk but is neither offered nor run.
- **Memory.** The agent keeps what it learns about you and your projects across sessions as Markdown notes:
  `~/.codezal/memory/global/` for everything and `~/.codezal/memory/projects/<project>/` for the repository a
  session works in (its folder outside one). A note has front matter (`name`, `description`, `type`: `user`,
  `feedback`, `project` or `reference`) and the fact as its body; each folder's `MEMORY.md` lists the notes, one
  line each. Every session's system prompt says where the folders are and holds both `MEMORY.md` files (8 KB of
  each at most), so the model reads a note when it is relevant and saves one when you tell it something worth
  keeping or ask it to remember. It saves with `write` and `edit`, so the mode decides as for any file outside the
  project: plan mode refuses, `ask` asks each time. The notes are plain files to read, change or delete; `"memory": false` in `config.json`
  leaves all of it out of the prompt.
