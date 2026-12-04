# Documentation Map

This directory separates long-term normative documents from dated, short-term
working documents. When documents disagree, the normative documents win, and
the conflict must be resolved by amending one of them explicitly.

## User help

- [User guide](help/README.md) — usage instructions for people and AI assistants,
  maintained alongside the product code. Use the matching release tag for
  installed versions.
- [Help maintenance](help-maintenance.md) — edit the shared Markdown source,
  regenerate llms.txt, and check links. Design proposals and worklogs do not
  establish which features a released version supports.

## Development

- [Develop Koushi](development.md) — building, testing, and packaging from
  source on macOS, Linux/WSL, and Windows.

## Normative (long-term, kept current)

These documents describe what the product and codebase must look like. They are
not dated snapshots; they are amended in place through review.

- [architecture/overview.md](architecture/overview.md) — the overall
  architecture blueprint: layers, crate boundaries, runtime model, async design
  rules, security model, QA model.
- [`../REPOSITORY_RULES.md`](../REPOSITORY_RULES.md) — root durable repository
  rules, read on every task: one short bullet per prohibition or mandatory
  procedure (authority order, architecture boundaries, state-machine discipline,
  security/privacy, QA cleanup, tests, collaboration, and documentation).
- [architecture/state-machine.md](architecture/state-machine.md) — normative
  reducer state-machine diagrams and guard notes.
- [architecture/i18n.md](architecture/i18n.md) — Rust-owned locale/display
  profile, catalog, pseudo-locale, RTL, and i18n headless gate rules.
- [policies/engineering-rules.md](policies/engineering-rules.md) — detailed
  policy, read by task: secrets, logging, async/runtime, GUI automation, text
  input, localization, test placement, concurrent work, UI presentation, search
  index, crate ownership, and build gates.

## Working documents (dated, short-term)

Dated plans, specs and worklogs are not kept once their work lands; git history
has them. The few that remain under `superpowers/`, `worklogs/` and `qa/` are
cited by code or read by tests. `upstream/` holds the upstream SDK feedback
notes.

## Operational notes

- [`/AGENTS.md`](../AGENTS.md) (repo root) — the essential contracts every
  agent session loads. Rules a check can enforce live in `scripts/check-*.mjs`
  instead.
- [`agents/`](agents/) — operational detail, one topic per file:
  [`environment.md`](agents/environment.md) (setup, toolchains, containers),
  [`verification.md`](agents/verification.md) (how to prove a change),
  [`qa-lanes.md`](agents/qa-lanes.md) (every lane, scenario, and evidence token),
  [`troubleshooting.md`](agents/troubleshooting.md) (known symptoms), and
  [`history.md`](agents/history.md) (superseded contracts).
  `scripts/check-agents-docs.mjs` checks the retired flags and scenario names
  in them.
