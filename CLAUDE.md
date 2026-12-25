# Nea: rules for agents

## The docs change in the same commit as the code

A commit that changes what Nea does also changes the page in `docs/` that
tells it. Do not ask for permission: this is part of the change.

- Before the commit, run `git diff --stat` and find the doc of each part
  that you changed: memory policy in `docs/memory.md`, features in
  `docs/features.md`, shortcuts in `docs/shortcuts.md`, extensions in
  `docs/extensions.md`, sign-in in `docs/sign-in.md`, privacy in
  `docs/privacy.md`, build steps in `docs/building.md`.
- Read the sections that tell the old behavior and correct them. Do not
  only add a paragraph at the end: a page that says two different things
  is wrong.
- A measurement goes into the "Results" of its page, and the figures of a
  new version go into the one performance table of the README.
- `docs/memory.md` has a table "Constants". The unit test
  `the_memory_doc_states_every_constant` fails when a public constant of
  `src/memory.rs` or a memory setting is not in that table, or has a
  different value there.
- The Notion pages "Nea — Rendimiento y benchmarks de RAM" and
  "Nea — Cómo gestiona la RAM" follow the same rule: a change of the
  memory policy updates both.

## Text

Docs, comments and commit messages are in English, ASD-STE100.
