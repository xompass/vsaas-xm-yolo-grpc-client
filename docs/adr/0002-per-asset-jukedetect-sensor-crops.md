# ADR 0002: Per-asset JukeDetect from sensor crops

| Field | Value |
| --- | --- |
| Status | **Accepted** |
| Date | 2026-12-29 |
| Authors | Rodolfo |
| Deciders | Repository maintainers |
| Scope | `vsaas-xm-yolo-grpc-client` (XET-1313) |
| Supersedes | |
| Superseded by | |

## Summary

When any **enabled** sensor on an asset has `extendedProperties.crop` active, call
gRPC `JukeDetect` once per frame via the same `--grpc-url` endpoints (composite
crops plus a full-frame model from `--default-jukebox-model`); otherwise use
`Detect`. Asset and sensor data come from the XEDGE **`asset-config`** gate. **Include
in context when** changing detection routing, crop normalization, or gRPC batching.
**Skip when** edits do not touch per-asset detection or sensor-driven crops.

---

## 1. Context

### 1.1 Ticket and goal

[Jira XET-1313](https://xompass.atlassian.net/browse/XET-1313) completes multi-model,
crop-aware detection for assets whose sensors declare crop settings. Today this XEDGE
module (`src/main.rs`) sends every `image` gate payload through a single
`Grpc::detect` call with optional client-side resize; it does not consume asset sync
payload or sensor geometry.

The gRPC service exposes `JukeDetect(CompositeInstructions)` (`yv4service.Crop` with
normalized `left` / `top` / `right` / `bottom`; `CompositeInstruction.model` is a
server-side alias). The jukebox handler applies `Crop` as fractions of the **decoded
image** it receives, then runs each instruction’s model. This deployment assumes each
`--grpc-url` target implements **both** `Detect` and `JukeDetect`.

### 1.2 Configuration sources

| Source | Purpose |
| --- | --- |
| XEDGE gate **`asset-config`** | Payload shaped like asset-sync output: top-level `asset_config` map keyed by asset id (see §1.3). Sensors include `extendedProperties` and `parameters.points`. |
| CLI **`--default-jukebox-model`** | Model alias for the mandatory full-frame instruction in `JukeDetect`. Not read from cloud asset attributes. |
| CLI **`--grpc-url`** | Same URL list for `Detect` and `JukeDetect`. |

### 1.3 Asset-config gate payload (reference)

Illustrative excerpt:

```json
{
  "asset_config": {
    "a4f82c1e90b73d5a6e8f1209": {
      "name": "…",
      "parent": { "name": "…" },
      "sensors": [
        {
          "id": "b7e3d9154ac8620f1b5c778e",
          "enabled": true,
          "extendedProperties": {
            "crop": { "enabled": true, "model": "coco" }
          },
          "parameters": {
            "points": [
              { "x": 732, "y": 168 },
              { "x": 730, "y": 406 }
            ]
          },
          "currentState": { "enabled": true }
        }
      ],
      "events": []
    }
  }
}
```

**Zone polygon (validated):** use the **top-level sensor `parameters.points`** array
(`{ "x", "y" }` per vertex, absolute native pixels). This matches sibling repo **`xompass-xm-va-sensors`** (`src/sensors/object_recognition.rs`,
`Parameters::poly()`): object-recognition sensors build the zone from
**`sensor.parameters`**, not from
`currentState.parameters` (that subtree holds volatile trigger/persistence options).
That crate ingests the same `asset_config` JSON on its XEDGE **`sensors`** gate;
this module uses gate **`asset-config`**.

Requires **at least three** points (a zone polygon, not a line or point). If
`points` is missing or has fewer than three vertices for a crop-enabled sensor, log a
warning and skip that sensor’s composite instruction.
Other sensor types (e.g. multizone `parameters.zones`) are out of scope for
`extendedProperties.crop`.

### 1.4 Image path and coordinates

Input images may be resized client-side (`--resize-to`) before gRPC. **`Crop` in
`CompositeInstruction` is always normalized** (`0..1`); the server multiplies by the
width and height of the JPEG it decodes. Therefore the module **may** send a resized
JPEG for `JukeDetect` the same as for `Detect`.

To build normalized crops from absolute polygons, the module still needs reference
dimensions `(W, H)` — the width and height of the **native** frame in which
`parameters.points` are defined (§2.7).

**Post-gRPC coordinates:** `Detect` and `JukeDetect` both yield **absolute** bounding
boxes in the coordinate space of the **JPEG sent to gRPC** (center-based
`AbsoluteDetection` frames). The jukebox server maps crop-local results back to that
full decoded image before responding. When `--resize-to` is used, the client **must**
apply the **same** resize-ratio remapping to detection frames as today (`Datum::resize_frame`
from native vs resized dimensions) for **either** RPC — no separate juke-specific path.
After remapping, the `detections` sink uses **absolute native pixels** (pre-resize
frame).

### 1.5 Related work (other repositories)

- **`xompass-xm-asset-sync`:** continues to publish asset-config payloads to the
  pipeline; may need sensor/extendedProperties sync details documented there.
- **`xompass-xm-yolo-grpc-rust`:** must register model aliases referenced by
  `extendedProperties.crop.model` and `--default-jukebox-model`.

This ADR does not define those services’ APIs.

---

## 2. Decision

### 2.1 Hold per-asset detection plan in memory

1. The module **must** handle XEDGE gate **`asset-config`** (not `IncomingParameters`)
   and maintain an in-memory `asset_config` map keyed by asset id (same id as `image`
   gate JSON `asset_id`). Replace or merge per deployment rules for XEDGE gates
   (last message wins unless implementation chooses merge; document in code if
   non-obvious).
2. For each asset, only **enabled** sensors participate in crop planning:
   - `sensor.enabled == true`, and
   - if `currentState` is present, `currentState.enabled == true`.
3. For each eligible sensor, read **`extendedProperties.crop`**:
   - **Defines crop settings** when `crop` object exists and **`enabled` is not
     `false`** (`enabled` defaults to **`true`** when omitted).
   - **`model`** (string, jukebox alias) is **required** when crop settings apply;
     if `crop` is present but `model` is missing or empty, log warning and **do not**
     add an instruction for that sensor (do not treat as juke-triggering alone unless
     another sensor qualifies).
4. Canonical `extendedProperties` shape:

```json
{
  "crop": {
    "enabled": true,
    "model": "coco"
  }
}
```

### 2.2 Choose `Detect` vs `JukeDetect` per frame

For each `image` gate message with `asset_id` = *A*:

| Condition | gRPC RPC | Call count |
| --- | --- | --- |
| No qualifying crop settings on any enabled sensor of *A* | `Detect` | **1** |
| Qualifying crop on ≥1 sensor and `--default-jukebox-model` is set | `JukeDetect` | **1** |
| Qualifying crop on ≥1 sensor but `--default-jukebox-model` **unset** | `Detect` | **1** (§2.5) |

At most **one** gRPC detection RPC per processed frame.

### 2.3 Full-frame model (`--default-jukebox-model`)

- New optional program argument **`--default-jukebox-model <alias>`**.
- When building `JukeDetect`, the full-frame instruction uses this alias (same
  semantics as `CompositeInstruction.model`).
- If the flag is unset and §2.2 would require `JukeDetect`, use §2.5 fallback.

### 2.4 Build `CompositeInstructions` (single RPC)

When §2.2 selects `JukeDetect`, send one `CompositeInstructions` message:

1. **Image:** JPEG bytes — same policy as today (original or `--resize-to` resized).
2. **Instructions** (`repeated CompositeInstruction`):
   - **One instruction per sensor** with qualifying crop settings (**no
     deduplication** of identical bbox/model pairs).
     - `crop`: cached normalized `Crop` for that sensor (§2.7; derived via §2.6).
     - `model`: `extendedProperties.crop.model`.
   - **Exactly one full-image instruction:**
     - `crop`: omitted / `None`.
     - `model`: `--default-jukebox-model`.

Use a stable instruction order (document in code). Post-process
`CompositeAbsoluteDetections` into the existing `detections` sink: merge successful
detections; log each `CompositeDetectionError` at warning level; convert to `Datum`
the same way as `Detect` (including resize-ratio adjustment per §1.4 when
`--resize-to` is set).

Use the same `--grpc-url` client for `JukeDetect` as for `Detect`.

### 2.5 Fallback when crops are configured but juke path is unavailable

If any enabled sensor on *A* has qualifying crop settings and
`--default-jukebox-model` is not set:

- Call **`Detect`** once.
- **Warn** with `asset_id`, that per-sensor crops were skipped, and that
  `--default-jukebox-model` is missing.
- Do **not** issue multiple RPCs or partial crops.

### 2.6 Crop geometry: polygon → normalized `Crop` (cache refresh only)

Computed **once per cache refresh** (§2.7), not on every `image` frame.

For each sensor with qualifying crop settings, compute a proto `Crop`:

1. Read **top-level `sensor.parameters.points`** (same field as va-sensors zone
   polygons). Vertices `{x, y}` in absolute native pixels; do **not** read
   `currentState.parameters.points`. Require **≥ 3** vertices (§1.3); otherwise
   warn and omit that sensor from the cache.
2. Axis-aligned minimum bounding box: `xmin`, `ymin`, `xmax`, `ymax` over all points.
3. Let `(W, H)` be native reference dimensions for the asset (§2.7).
4. Proto `Crop`:
   - `left = xmin / W`
   - `top = ymin / H`
   - `right = xmax / W`
   - `bottom = ymax / H`
5. Clamp to `[0, 1]`; require `left < right` and `top < bottom`. If invalid, warn and
   omit that sensor from the cache.

**Resized JPEG:** Because `Crop` is normalized, fractions derived from `(W, H)` and
native polygon coordinates remain valid on the decoded resized image **when aspect
ratio matches** the native frame. If `--resize-to` changes aspect ratio, crop regions
may drift (same class of issue for both RPCs); detection frame remapping is still
shared per §1.4.

### 2.7 Per-asset geometry cache

Maintain one cache entry per `asset_id` that holds everything needed to assemble
`JukeDetect` crop instructions without recomputing geometry each frame:

| Field | Content |
| --- | --- |
| `(W, H)` | Native frame width and height used for §2.6. |
| Per crop `sensor_id` | Fingerprint of `parameters.points`, cached proto `Crop` from §2.6, and `extendedProperties.crop.model`. |

**Refresh** the entry for *A* when any of:

- First time `(W, H)` is known for *A* (decode native JPEG dimensions from an `image`
  frame **before** optional `--resize-to`, or read header from original gate bytes).
- **`asset-config`** updates *A* (crop flags, model, or points).
- A crop sensor’s **points fingerprint** no longer matches the cached value.

On refresh, re-run §2.6 for affected sensors and update stored `Crop` values. On each
`image` frame, **read** cached `Crop` + model when building `CompositeInstructions`.

**Invalidate** the entry when `asset-config` removes *A* or removes all crop sensors
for *A*.

Do not use resized dimensions as `(W, H)` for §2.6.

### 2.8 Asset-config missing or unknown asset

If `asset_id` is absent from the in-memory map:

- Treat as **no crop settings** → `Detect`.
- Log **debug** once per `asset_id`.

### 2.9 Dependencies (approved)

- Bump `xompass-object-detection` git dependency to rev **`a423478`**.
- Enable crate feature **`jukebox`** (in addition to `grpc` as needed) for
  `Jukebox` / `composite_instructions` / `juke_detect`.

---

## 3. Consequences

### Positive

- One round-trip per frame with multiple models and regions.
- Normalized crops interoperate with optional client resize without a separate juke URL.
- Deploy-time default full-frame model via one CLI flag.

### Negative

- Stateful coupling to `asset-config` gate freshness.
- Requires per-asset geometry cache (`(W, H)` + per-sensor normalized `Crop`).
- Operators must set `--default-jukebox-model` wherever sensor crops are used.

### Follow-ups

- Implement gate handler and README updates (`asset-config`, new flag).
- Integration tests using asset-config fixtures and jukebox-capable server.
---

## 4. Open questions

No open questions remain; awaiting **explicit engineer acceptance** (ADR 0001 §2.6).

Resolved record (2026-12-30). Keep the **Question** text as originally asked; do not
replace with a short label when archiving answers.

| # | Question | Owner | Resolution |
| --- | --- | --- | --- |
| 1 | Exact JSON schema in sensor `extendedProperties` for “defines crop settings” (required keys, model alias field name, optional flags). | Engineer | §2.1.3–2.1.4: `crop` object; `enabled` defaults true; `model` required. Example in §2.1.4. |
| 2 | Where does the sensor polygon live in parameters JSON (`currentState`, `parameters`, triggers, other)? Vertex format `[x,y]` vs `{x,y}`? | Engineer | Top-level `sensor.parameters.points` as `{ "x", "y" }` (§1.3, §2.6); aligned with `xompass-xm-va-sensors`. Asset payload via XEDGE gate **`asset-config`**. |
| 3 | How are asset **attributes** (`default_detection_model`) delivered in XEDGE `asset_config` today — new fields on `AssetConfig`, nested `attributes`, or separate parameters key? Parent resolution shape? | Engineer | Out of scope: full-frame model is CLI **`--default-jukebox-model`** (§2.3), not asset attributes. |
| 4 | One crop instruction per sensor with settings, or deduplicate identical bbox+model pairs? | Engineer | One instruction per sensor; **do not** deduplicate (§2.4). |
| 5 | For `--resize-to`: forbid on juke assets, always send full-res JPEG for `JukeDetect`, or scale polygons — which is required for XET-1313 acceptance? | Engineer | Normalized `Crop`; resized JPEG allowed (§1.4, §2.6). Same resize-ratio remapping for `Detect` and `JukeDetect` (§1.4). |
| 6 | Filter sensors with `enabled: false` / `currentState.enabled` when scanning for crops? | Engineer | Yes: §2.1.2 (`enabled` and `currentState.enabled` when present). |
| 7 | Approved `xompass-object-detection` git rev and `jukebox` feature enablement in `Cargo.toml`. | Engineer | Rev **`a423478`** and **`jukebox`** feature (§2.9). |
| 8 | Same `grpc-url` list for jukebox upstream as for `Detect`, or separate CLI flag? | Engineer | Same **`--grpc-url`**; server must support `JukeDetect` (§1.2, §2.4). |

---

## 5. Implementation addendum

### 2026-12-30

- **`asset-config` gate:** wired to xm-asset-sync `asset-config` sink; each message
  replaces crop config (`load_crop_config_from_gate`).
- **CLI:** `--default-jukebox-model`; dependency `xompass-object-detection` @
  `a423478` with `jukebox` + `grpc` features.
- **Instruction order:** per-sensor crop instructions sorted by `sensor_id`,
  then the full-frame instruction last.

### 2026-12-30 (immutable plan + dimension cache)

- **`AssetDetectionPlan`** is immutable; rebuilt in `main()` via
  `build_detection_plan` and shared with workers as `Arc` (no mutex).
- **Frame size table:** `asset_id` → `(W, H)` from the first `image` gate JPEG
  header per asset (`cache_asset_dimensions` + `spawn_blocking` on the main
  loop). Mid-run resolution change is **out of scope**: polygons use absolute
  pixels for a given frame size; a different size implies updated points in
  `asset-config`, not a client-side refresh of cached `(W, H)`.
- **`asset-config`:** replaces `crop_config` from each snapshot; each message rebuilds
  the plan (aligned with xm-asset-sync XET-1253 cache invalidation).
  Assets with crop config but no row in the dimension table are **pending** (use
  `Detect` until the first image supplies `(W, H)`).
- **Logging:** `debug!` per sensor crop bbox on plan build; missing plan entry is
  silent (`Detect`); §2.5 fallback → `warn!` each frame. (`--default-jukebox-model`
  is fixed for the process lifetime.)