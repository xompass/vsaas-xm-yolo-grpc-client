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

Agentic work follows **[vsaas-edge-ai-agent-standards](https://github.com/xompass/vsaas-edge-ai-agent-standards)**.
At the start of agentic work, read `AGENTS.md` there (once per session), then this repo’s
[ADR 0001](docs/adr/0001-adr-process-for-agents.md) §6 index and any domain ADRs that apply
(e.g. [ADR 0002](docs/adr/0002-per-asset-jukedetect-sensor-crops.md)).

Changes to shared ADR protocol (`docs/adr/0001`, `TEMPLATE.md`) must be **documented** and
submitted as a **PR to the standards repo** only ([ADR 0001 §2.8](docs/adr/0001-adr-process-for-agents.md)).

## Scope reminders

- Only commit or open PRs when asked; follow repository commit and PR workflows in user/tool instructions.
- Do not commit secrets, credentials, or local-only config.
- Local verification helper: `./test.sh image.jpg` (see README).