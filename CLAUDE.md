# Codezal

Notes for people and coding agents working on this repository.

## Rules

- Explain a decision by its reason. Commit messages, branch names, pull request titles and descriptions, code comments,
  test names and committed documents say why something is done, not which other project it resembles; they hold no
  paths into other repositories. Code adapted from elsewhere keeps the copyright and license notice its license
  requires.
- Commit messages, pull request titles and descriptions are written in English. 
- `PRD.md`, `TASKS.md` and anything under `docs/` are local working notes and stay out of the repository (they
  are in `.gitignore`).


The `after-change` workflow (`.claude/workflows/after-change.js`) reviews a finished branch before it is merged: it
runs the checks above on the changed files only, one at a time, has one reviewer per kind of problem, and keeps a
finding only when a second agent could not refute it. It runs only when the person asks for a workflow.
