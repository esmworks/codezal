# Commands, rewind and branches

This page covers the `/init`, `/review` and `/goal` commands, and how `/rewind` and `/branch` take a session back to an earlier message.

## `/init`

`/init` asks the model to explore the project (how to build, test and lint it, its layout and conventions, what an agent must know) and write `AGENTS.md` at the repository's root, or in the working folder outside a repository.

- An `AGENTS.md` already there is improved rather than replaced.
- What a `CLAUDE.md`, `.cursorrules` or `.github/copilot-instructions.md` says is taken into account.
- Words after it add to the instructions (`/init the release steps`).
- It is an ordinary turn, asked about as any other.

## `/review [target]`

`/review [target]` asks the model to review changes and report findings by severity, with file and line, or to say that nothing blocks.

| Target | What is reviewed |
| --- | --- |
| none | the uncommitted changes (staged, unstaged and untracked) |
| a branch (`/review main`) | what HEAD has since it left that branch |
| a commit (`/review HEAD~1`) | that commit |
| other words (`/review main the error paths`) | they say what to focus on |

For that turn alone, and its subagents, `write` and `edit` are refused and commands are treated as in plan mode: one that only reads runs, any other is asked about, also in full access. The session's mode does not change.

## `/goal <text>`

`/goal <text>` sets a goal the model keeps working toward. When it ends an answer without saying the goal is reached (`[GOAL_DONE]` on a line of its own) or that it cannot go on without you (a line starting with `[GOAL_BLOCKED]`), the turn goes on with a short note sending it back, up to 30 times.

- `/goal pause`, `/goal resume` and `/goal stop` hold, take up and drop it.
- Stopping the turn drops it too.
- The goal is kept with the session, so it stands when the session is opened again.

## Rewind

Before each of your messages and when its turn ends, the files of the project are recorded, so `/rewind` (or Esc twice on an empty input) can take you back to an earlier message.

- Choose "Conversation and files" to put back what the turns since then changed, or "Conversation only" to keep the files. What you or another session changed between turns stays as it is.
- The conversation from that message on is removed and the message goes back into the input, to send again or change.
- `/redo` undoes the last rewind, files included, until you send the next message.

### What is recorded

- Files are recorded only inside a git repository (not in your home folder or `/`), in a separate git store under `~/.codezal/snapshots/` that leaves your repository's own history, index and stash alone.
- What the repository ignores (`.gitignore`, `.git/info/exclude`) is not recorded, nor are changes outside the repository.
- Recordings are kept 30 days.
- A recording that fails or takes longer than 20 seconds turns recording off for the rest of the session, and the conversation can still be rewound.
- Subagents record nothing, and a rewind is refused while a turn is running.

## Branches

`/branch` lists your messages; choosing one starts a new session with the conversation before it, opens it, and puts the message in the input to send again or change. The conversation you branched from stays as it was.

- `/branches` lists every branch of the conversation as a tree to switch between; `/sessions` marks them too.
- Switching closes the session left, as opening any session does, so its background commands stop.

### Files and branches

Branching and switching change the conversation only, never your files: what is on disk is what the last turn of any branch left, and `/rewind` is the way to put files back.

### What a branch can and cannot do

- In a branch, the messages it copied cannot take the files back (their recordings belong to the other conversation).
- Its subagents can be looked at but not continued.
- A branch starts its own cost at zero.
- Deleting the conversation it came from leaves the branch.
