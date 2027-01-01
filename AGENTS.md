# Working on Antitone

**Read [architecture](docs/architecture.md) in full before writing or modifying application code, even for small edits.** Consult [development](docs/development.md) and the [topic guides](docs/README.md) as needed.

## Design

Most application code is agent-written. Even recently merged code is not an endorsed design pattern. Apply the architectural principles, raise material conflicts and question inherited conclusions, including your own.

**Keep the task focused, not the diff small.** Within the agreed scope, feel free to replace a feature’s implementation entirely. Remove obsolete layers and coordination, including in its callers.

Think beyond the change you’re authorized to make. Investigate opportunities to improve shared infrastructure, but discuss fundamental changes before making them unless already delegated.

## Requirements

Only attribute a requirement to the user if they explicitly established it. Suggestions invite judgment. Plans don’t authorize work. In code and documentation, distinguish current choices and their consequences from standing requirements.

Ask before weakening or removing a product commitment, value or guiding principle, even if its origin is unclear. Preserve the commitment, not necessarily the algorithm, representation or library.

## Working in this repository

For substantive changes, resume the task’s worktree or fetch and create a worktree under `.worktrees/` with a new branch from the latest `origin/main`. Keep edits and verification artifacts there. At major milestones and before integration, refresh guidance and check what changed on main.

Use the [contributor build workflow](docs/build-and-run.md#build-and-run), including shared native setup. Use available hardware within scope, allowing for concurrent use. Keep disposable dependencies, experiments and outputs in `.cache/`; maintained tools belong in `scripts/` or `native/`.

Samples are private, read-only, ignored and never committed. System installations and automation of other applications require explicit authorization. Respect setup and download approvals.

For editor work, use the [shared UI components](crates/editor/src/editor/ui.rs). Prefer clearer controls to explanatory prose. Verify both the component and the composed feature.

Keep scratch notes out of commits. Record shared decisions in the issue or PR. Keep agent instructions out of `docs/`. Read and follow the [documentation guidelines](.pi/skills/documentation/SKILL.md) before editing any guide or README.

## Delivery

An explicit “wrap up” or “integrate” request authorizes PR delivery. Read and follow the [integration procedure](.pi/skills/integrate/SKILL.md), including independent fresh-context review for substantial changes, local Metal checks and watching CI to green. The user merges. Pushing directly to `origin/main` requires a separate request.
