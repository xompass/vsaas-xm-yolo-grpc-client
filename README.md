# vsaas-xm-yolo-grpc-client

Simpler version of [xm-yolo-offsite](https://github.com/xompass/xompass-xm-yolo-offsite).

## XEDGE Parameters

None. Use program params.

Program params:

```
vsaas-xm-yolo-grpc-client 0.0.0

USAGE:
    vsaas-xm-yolo-grpc-client [OPTIONS] --backpressure <backpressure> --grpc-timeout-s <grpc-timeout-s>

FLAGS:
    -h, --help       Prints help information
    -V, --version    Prints version information

OPTIONS:
        --backpressure <backpressure>                      how many inputs can be processed concurrently
        --bridge-base <bridge-base>
            vsaas bridge api base url [default: https://bridge.xompass.com]

    -t, --grpc-timeout-s <grpc-timeout-s>                  timeout for grpc in secs
        --grpc-url <grpc-url>...                           one or more grpc urls
        --token-from-credential <token-from-credential>    credential id @ vsaas.ai
        --token-timeout-s <token-timeout-s>                timeout for retrieving token in secs [default: 10]
        --isolate-license-plates                           enable isolation of license-plate detections over a dedicated sink 
        --resize-to <w,h>                                  enable the resize of image to be sent for detection
        --resize-filter-type <filter-name>                 set the filter type to use in resize operation. Options are 'nearest', 'triangle', 'catmullrom', 'gaussian', 'lanczos3'; default to triangle.
        --default-jukebox-model <alias>                    full-frame model alias for JukeDetect when sensor crops are active (see gate asset-config)

```

## XEDGE Routes

### Sink: detections

Same format as [xm-yolo-offsite](https://github.com/xompass/xompass-xm-yolo-offsite).

### Gate: image

Jsonmeta image. Same format as meta-image in [xm-yolo-offsite](https://github.com/xompass/xompass-xm-yolo-offsite).

### Gate: asset-config

Same `asset_config` JSON as the [asset-sync](https://github.com/xompass/xompass-xm-asset-sync)
**asset-config** sink. When any enabled sensor on the frame’s asset has
`extendedProperties.crop` active (and a model alias), the module calls gRPC
`JukeDetect` once per frame using `--grpc-url` and `--default-jukebox-model` for
the full-frame instruction; otherwise it calls `Detect`. See
[ADR 0002](docs/adr/0002-per-asset-jukedetect-sensor-crops.md).

## Testing

```
./test.sh image.jpg
```

## Example: `polygon_to_crop_viz`

Debug helper for [ADR 0002](docs/adr/0002-per-asset-jukedetect-sensor-crops.md) crop geometry:
loads an asset reference image and sensor polygons from the vsaas API, runs the same
`polygon_to_crop` path as production, and writes a PNG with overlays (polygons,
bbox, sensor name).

Requires a project API key with read access to assets (e.g. `assets:read` or
`all:read`). Auth follows [api.vsaas.ai](https://api.vsaas.ai/explorer/):
`POST /ApiKeys/auth`, then `X-API-Key` + `access_token` on requests.

```bash
cargo run --example polygon_to_crop_viz -- [OUT.png]
cargo run --example polygon_to_crop_viz -- --clear-token-cache [OUT.png]
```

Default output file: `polygon_to_crop_viz.png`.

On first run, prompts for **asset id** and **API key** (Enter keeps cached values).
They are stored in `~/.cache/vsaas-polygon-to-crop-viz.json` (or
`$XDG_CACHE_HOME/vsaas-polygon-to-crop-viz.json`), mode `0600` on Unix, together
with a cached `aks_` session until expiry. Use `--clear-token-cache` or
`VSAAS_INVALIDATE_TOKEN_CACHE=1` to drop only the session.

| Variable | Purpose |
| --- | --- |
| `VSAAS_API_BASE` | API root (default `https://api.vsaas.ai/api`) |
| `VSAAS_ASSET_ID` | Skip asset id prompt |
| `VSAAS_API_KEY` | Skip API key prompt |
| `VSAAS_SESSION_TOKEN` | Use this `aks_` token instead of auth/cache |

---

## Build

As any other rust project:

```bash
cargo build
```

To make docker images for `aarch64` and `x86_64`

```bash
make
```

To make and push docker manifest with all archs:

```bash
make manifest
```

## Template

This project was initialized using this [template](https://github.com/xompass/xompass-edge-module-rs).

More on [cargo-generate](https://github.com/cargo-generate/cargo-generate).

Add me as a favorite:

```toml
# ~/.cargo/cargo-generate.toml
[favorites.xm]
description = "Xompass Edge Module"
git = "git@github.com:xompass/xompass-edge-module-rs.git"
# branch = "<optional-branch>"
# subfolder = "<optional-subfolder>"
```

Now you can:

```bash
cargo generate xm
```
