# Agent instructions

Guidance for humans and coding agents working in this repository.

## Project

Rust XEDGE edge module: `vsaas-xm-yolo-grpc-client`. It receives images on the XEDGE `image` gate, runs object detection via gRPC, and emits results on the `detections` sink. See [README.md](README.md) for CLI flags, routes, build, and tests.

## Commits

Follow [Conventional Commits](https://www.conventionalcommits.org/):

```
<type>[optional scope]: <description>

[optional body]

[optional footer(s)]
```

Common types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`.

Examples:

- `fix: honor grpc timeout when bridge is slow`
- `feat(detector): add resize filter override`
- `chore: bump xedge to v0.5.2`

Use imperative mood in the subject. Keep the subject line ≤ 72 characters when practical.

Do not create git commits unless the user explicitly asks.

## Quality gates

All changes must pass Clippy with no warnings before they are considered done:

```bash
cargo clippy --all-targets -- -D warnings
```

Also ensure the project still builds and tests pass when relevant:

```bash
cargo build
cargo test   # when tests exist or are added
```

Fix Clippy findings in code; do not blanket-allow lints without a strong, documented reason.

## Rust layout and style

- Match existing style in the file you edit (imports, error handling, XEDGE/xompass patterns).
- Prefer minimal diffs; do not refactor unrelated code.
- **Library-style modules:** Do not use `mod.rs` barrels. Prefer a single file per module, e.g. `src/detector.rs` with `mod detector;` in `lib.rs` or `main.rs`, instead of `src/detector/mod.rs`.
- This crate is currently a binary (`src/main.rs`). If it gains a `lib` target or shared internal modules, apply the same rule under `src/`.

## Dependencies

Do not add, remove, or upgrade crates in `Cargo.toml` (including git pins, features, or workspace members) without **explicit engineer approval**.

When a new dependency seems necessary:

1. Stop and propose it: crate name, version or git ref, why existing deps cannot cover the need, and binary/size/license impact if relevant.
2. Wait for approval before changing `Cargo.toml`.

Internal git dependencies (`xedge`, `xompassutil`, `xompass-object-detection`, etc.) must stay on approved tags/revs unless the engineer requests a bump.

## Architecture decision records (ADR)

Authoritative process: [ADR 0001](docs/adr/0001-adr-process-for-agents.md).

- **All agentic changes** must be backed by an **Accepted** ADR under `docs/adr/` before
  implementation (see ADR 0001 §3 for narrow exceptions).
- **Before coding:** use the index in ADR 0001 §6 (short titles + one-line summaries);
  open full ADRs only when the summary applies. Each ADR has a required `## Summary` for
  the same purpose (ADR 0001 §4.6). Keep new ADR titles short; put routing detail in Summary.
- **Prior ADRs are binding** unless superseded. Do not contradict an Accepted ADR; write
  a new ADR that supersedes it instead.
- **Immutability:** never rewrite an Accepted ADR’s Decision (or Context / Consequences);
  status/supersession links per ADR 0001 §4.3. **Implementation addendum:** minor
  clarifications discovered during implementation may be appended under
  `## Implementation addendum` (ADR 0001 §2.7, §4.7) — not a substitute for superseding
  an ADR when behavior changes.
- **Exhaustiveness:** draft ADRs as **Proposed**, ask the engineer to resolve every open
  question, then ask for **explicit acceptance** before changing code (ADR 0001 §2.6). If
  anything material is unclear, ask — do not guess.
- **Never infer acceptance:** filling open questions, approving dependencies, or sending
  revision notes does **not** accept an ADR. Only the engineer ends iteration; the agent
  sets **Accepted** and updates the index only after an unambiguous accept in chat or
  review (e.g. “Accept ADR 0002”).

New ADRs: copy [docs/adr/TEMPLATE.md](docs/adr/TEMPLATE.md), use the next `NNNN` id, set
**Authors** from `git config user.name` (repository root; see ADR 0001 §4.5). Add a row to
the index in ADR 0001 §6 **only** in the same change where the engineer explicitly
accepted the ADR.

## Scope reminders

- Only commit or open PRs when asked; follow repository commit and PR workflows in user/tool instructions.
- Do not commit secrets, credentials, or local-only config.
- Local verification helper: `./test.sh image.jpg` (see README).