# ADR 0001: ADR process for agents

| Field | Value |
| --- | --- |
| Status | **Accepted** |
| Date | 2026-12-29 |
| Authors | Rodolfo |
| Deciders | Repository maintainers |
| Scope | `vsaas-xm-yolo-grpc-client` and any agent-driven work in this repository |

## Summary

How agents must use ADRs in this repository: every agentic change needs an **Accepted**
ADR before code, prior ADRs must be respected, committed ADRs are immutable (supersede
only). **Include in context** when you will create, accept, or implement any agent-driven
change, or when unsure if an existing ADR already applies. **Skip** when making typo-only
edits with no behavior change and no ADR governs the area (see §3.2).

---

## 1. Context

Coding agents can modify this codebase quickly. Without durable, reviewable decisions,
changes drift from intent, repeat rejected approaches, or conflict with earlier design.

We need a single, explicit process so that:

- Every meaningful agent-driven change has a written decision **before** implementation.
- Agents discover **only** the ADRs relevant to the task (via short titles, index
  summaries, and each ADR’s **Summary** section), not the entire history on every turn.
- Historical decisions remain auditable: committed ADRs are immutable.

This ADR does not replace human review, `AGENTS.md`, or Conventional Commits. It adds a
required architecture layer for agentic work.

### 1.1 Definitions

| Term | Meaning |
| --- | --- |
| **Agentic change** | Any change to repository content (source, config, scripts, CI, docs that encode behavior) that an agent proposes or performs on behalf of an engineer, except items listed in §3.2. |
| **ADR** | A numbered markdown file under `docs/adr/` that records context, decision, and consequences for one coherent decision. |
| **Backed by an ADR** | An **Accepted** ADR exists whose scope covers the change, and the implementation matches that ADR. |
| **Iterate the ADR** | Draft or revise an ADR while status is **Proposed**, resolve open questions with the engineer, then set **Accepted** before merging dependent code. |

### 1.2 Relationship to other guidance

- [`AGENTS.md`](../../AGENTS.md) summarizes agent obligations; this ADR is authoritative
  for ADR workflow details.
- Dependency changes still require explicit engineer approval per `AGENTS.md`; the ADR
  must document the approved dependency change.

---

## 2. Decision

### 2.1 Mandatory ADR backing

All agentic changes **must** be backed by at least one **Accepted** ADR before the
agent implements or commits the corresponding code (see §5 workflow).

If no existing ADR covers the work, the agent **must** create a new **Proposed** ADR,
iterate with the engineer until it is exhaustive and **Accepted**, then implement.

### 2.2 Consider prior ADRs

Before drafting a new ADR or writing code, the agent **must**:

1. Read the index table in §6 (titles + summaries + status).
2. Open **only** ADRs whose summary or title plausibly applies; read the full document
   for those.
3. Ensure the planned change does not conflict with an **Accepted** ADR. If it does,
   stop and either narrow the change or write a superseding ADR (§4).

Agents **must not** load every ADR into context by default.

### 2.3 Immutability and supersession

Once an ADR is **Accepted** and committed to the default branch (or merged via PR), its
body **must not be edited** except for non-semantic fixes explicitly allowed in §4.3.

To change a decision:

1. Add a new ADR with the next number.
2. Set the new ADR’s status to **Accepted** (after review).
3. Set the old ADR’s status to **Superseded by NNNN** (status line only—see §4.3).
4. Cross-link: new ADR cites what it supersedes; old ADR cites the replacement.

Rejected explorations remain as **Rejected** for history; do not delete.

### 2.4 Exhaustiveness and clarification

ADRs **must be exhaustive** for the decision they record: enough detail that another
agent or engineer could implement without guessing.

The agent **must ask the engineer for clarification** when any of the following are
unclear:

- Requirements, acceptance criteria, or out-of-scope boundaries.
- Choice between materially different designs.
- Compatibility with XEDGE, gRPC, sibling crates, or deployment environments.
- Security, credentials, PII, or network exposure.
- Performance, timeout, or resource limits.
- Whether an existing ADR already governs the change.

**Do not implement** until open questions in the ADR (§7 template) are answered and the
ADR is **Accepted**, unless the engineer explicitly waives ADR iteration for a named
emergency fix (that waiver itself should be recorded in a follow-up ADR).

### 2.5 ADR before code

Order of work:

1. Identify relevant existing ADRs (index + summaries).
2. Draft or update a **Proposed** ADR (new file only; never rewrite accepted bodies).
3. Engineer review → **Accepted**.
4. Implement code/tests/docs per the ADR.
5. PR/commit references ADR id(s) in subject or body (e.g. `Refs ADR 0002`).

---

## 3. Scope of coverage

### 3.1 Changes that require an ADR

Non-exhaustive list; when in doubt, write an ADR:

- New features or behavior changes in detection, gRPC, XEDGE routes, or configuration.
- Refactors that alter module boundaries, public CLI flags, or wire formats.
- Error-handling policy, retries, timeouts, logging semantics.
- New or changed integration with `xompass-object-detection`, gRPC server, or XEDGE.
- Build, CI, or release behavior that affects artifacts or deployment.
- Documentation that encodes normative behavior (not pure typo fixes).

### 3.2 Changes that do not require a new ADR

Still subject to §2.2 if an existing ADR governs the area:

- Typo/format-only edits with no semantic change.
- Changes explicitly prescribed by an **Accepted** ADR (implementation work only).
- Version bumps of internal git dependencies **after** engineer approval documented in
  an ADR or explicit chat instruction tied to an ADR ticket.

If unsure whether §3.2 applies, treat the work as §3.1 and ask the engineer.

---

## 4. ADR file rules

### 4.1 Location, title, and slug

- Path: `docs/adr/NNNN-short-slug.md`
- `NNNN`: four-digit zero-padded sequence, monotonic (next free number).
- **Title (H1):** short and concise — typically **≤ 8 words** after `ADR NNNN:`.
  Example: `ADR 0002: gRPC detect timeouts`. Put routing detail in **Summary**, not the
  title.
- **Slug:** lowercase hyphenated keywords from the title, usually **≤ 5** segments
  (e.g. `0002-grpc-detect-timeouts.md`).
- **Summary (required):** see §4.6.

### 4.2 Status values

| Status | Meaning |
| --- | --- |
| **Proposed** | Under discussion; must not drive implementation. |
| **Accepted** | Authoritative; implementation may proceed. |
| **Rejected** | Considered and not adopted; kept for history. |
| **Superseded by NNNN** | No longer authoritative; see replacement ADR. |

### 4.3 Allowed edits after commit

| ADR status | Allowed edits |
| --- | --- |
| **Proposed** | Full edits while iterating before acceptance. |
| **Accepted** | **Only** the status row (e.g. to **Superseded by NNNN**) and adding a single
  forward-link blockquote at the top pointing to the superseding ADR. **No** changes to
  Context, Decision, or Consequences prose. |
| **Rejected** / **Superseded** | Status row and supersession links only, same as above. |

### 4.4 Language

ADRs in this repository are written in **English** unless a later ADR decides otherwise.

### 4.5 Metadata: Authors

The **Authors** field in the metadata table must be the value of `git config user.name`
run from the repository root at the time the ADR is drafted:

```bash
git config user.name
```

- Use that string exactly (trim surrounding whitespace). Do not substitute placeholders
  such as "Engineering", "Agent", or the engineer’s display name from chat.
- If the command prints nothing, **stop** and ask the engineer to set `user.name` or to
  supply the author string explicitly before accepting the ADR.
- **Deciders** remain human roles (e.g. repository maintainers); they are not inferred from
  git config unless the engineer says otherwise.

### 4.6 Metadata: Summary (agent routing)

Every ADR **must** include a `## Summary` section immediately after the metadata table
and before the first `---` or numbered section.

The summary is for **context selection**, not the full decision. In **2–5 sentences** (or
≤ 80 words), state:

1. What the ADR decides (topic only).
2. **Include in context when** … (concrete triggers).
3. **Skip when** … (if applicable; otherwise say “Skip when this area is out of scope”).

Do not duplicate the Decision section; do not rely on a long title to carry this
information.

---

## 5. Agent workflow (checklist)

```text
[ ] Read ADR 0001 §6 index — titles + summaries + status
[ ] Open and read full text only for plausible ADRs
[ ] If gap: create NNNN-short-slug.md as Proposed (§7)
[ ] Short H1 title + required ## Summary
[ ] Set Authors from: git config user.name (repository root)
[ ] Fill Open questions; ask engineer until empty
[ ] Engineer sets Accepted; update §6 index (title + summary + link)
[ ] Implement change strictly per ADR
[ ] clippy / build / test per AGENTS.md
[ ] Commit/PR references ADR number(s)
```

---

## 6. Index (maintain manually)

| ID | Title | Summary (one line) | Status |
| --- | --- | --- | --- |
| 0001 | [ADR process for agents](0001-adr-process-for-agents.md) | Mandatory ADR workflow, immutability, supersession; read for any agentic change. | Accepted |

When adding ADR `NNNN`, append a row with the **same one-line summary** as in that ADR’s
`## Summary` (first sentence or a tight merge of include/skip triggers).

---

## 7. Template for new ADRs

Copy from `docs/adr/TEMPLATE.md` or the structure below.

Required header order:

1. **Title** — `# ADR NNNN: <short title>` (§4.1)
2. **Metadata table** — Status, Date, Authors (`git config user.name`), Deciders, Scope,
   Supersedes / Superseded by
3. **Summary** — `## Summary` (§4.6), then `---`
4. **Context** — Facts, constraints, links to code/README/issues
5. **Decision** — Normative, testable statements
6. **Consequences** — Positive, negative, follow-ups
7. **Open questions** — Must be empty before **Accepted**

---

## 8. Consequences

### Positive

- Traceable decisions; agents align with prior work.
- Short titles and summaries keep context focused.
- Supersession preserves history without silent edits.

### Negative

- Overhead for small changes; §3.2 mitigates only obviously trivial edits.
- Index must be updated manually until automation exists.

### Follow-ups

- None required for ADR 0001. Future ADRs may define domain-specific conventions (gRPC,
  detector configuration, XEDGE gates).

---

## 9. Open questions

None (accepted).