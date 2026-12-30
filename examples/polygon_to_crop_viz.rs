//! Overlay sensor crop polygons and `polygon_to_crop` bboxes on an asset reference image.
//!
//! Calls the [cloud-api](https://api.vsaas.ai/explorer/) (default `https://api.vsaas.ai/api`):
//! `POST /ApiKeys/auth`, `GET /Assets/:id/container` (`_background` metadata), `GET
//! /Assets/:id/container/download/:file`, `GET /Assets/:id/sensors/withCurrentState`.
//! Auth: `X-API-Key: aks_…` and `access_token` query (LoopBack). Override `VSAAS_API_BASE`.
//!
//! ```text
//! cargo run --example polygon_to_crop_viz -- [OUT.png]
//! cargo run --example polygon_to_crop_viz -- --clear-token-cache [OUT.png]
//! ```
//!
//! Drop cached `aks_` session: `--clear-token-cache` or `VSAAS_INVALIDATE_TOKEN_CACHE=1`.

use anyhow::{Context, bail};
use image::{DynamicImage, ImageReader, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    env,
    fs,
    io::{self, Cursor, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use vsaas_xm_yolo_grpc_client::asset_detection_plan::{
    AssetConfigGatePayload, CropSensorConfig, NativeDimensions, load_crop_config_from_gate,
    polygon_to_crop,
};

const DEFAULT_API_BASE: &str = "https://api.vsaas.ai/api";
const DEFAULT_DATASOURCE_NAME: &str = "AssetStorageService";
const SESSION_REFRESH_SKEW: Duration = Duration::from_secs(60);
const ERROR_BODY_LIMIT: u64 = 4096;

fn main() -> anyhow::Result<()> {
    let (clear_token_cache, out) = parse_cli_args();
    if clear_token_cache {
        Cache::invalidate_session_cache()?;
        log_line("invalidated cached session token (asset id / API key kept)");
    } else if should_invalidate_token_cache_from_env() {
        Cache::invalidate_session_cache()?;
        log_line("invalidated cached session (VSAAS_INVALIDATE_TOKEN_CACHE)");
    }

    let api_base = env::var("VSAAS_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
    let mut cache = Cache::load()?;
    let asset_id = prompt_or_cached(
        "vsaas asset id",
        env::var("VSAAS_ASSET_ID").ok(),
        cache.asset_id.as_deref(),
        false,
    )?;
    let api_key = prompt_or_cached(
        "vsaas API key",
        env::var("VSAAS_API_KEY").ok(),
        cache.api_key.as_deref(),
        true,
    )?;
    if cache.api_key.as_deref() != Some(api_key.as_str()) {
        cache.invalidate_session();
        log_line("API key changed; dropped cached session");
    }
    cache.asset_id = Some(asset_id.clone());
    cache.api_key = Some(api_key.clone());
    cache.save()?;

    log_line(&format!("api_base={api_base} asset_id={asset_id}"));

    let session = cache
        .session_token_for(&api_base, &api_key)
        .context("ApiKeys/auth")?;
    log_line(&format!("session {}", redact_secret(&session)));

    let client = VsaasClient::new(&api_base, &session);

    let jpeg = client
        .download_reference_jpeg(&asset_id)
        .context("reference image")?;
    let decoded = ImageReader::new(Cursor::new(&jpeg))
        .with_guessed_format()
        .context("guess reference image format")?
        .decode()
        .context("decode reference image")?;
    let (width, height) = (decoded.width(), decoded.height());
    let mut canvas = decoded.to_rgba8();
    log_line(&format!(
        "reference image decoded: {width}×{height} ({} bytes on wire)",
        jpeg.len()
    ));

    let sensors = client
        .sensors_with_current_state(&asset_id)
        .context("sensors/withCurrentState")?;
    let crop_sensors =
        crop_sensors_for_asset(&asset_id, &sensors).context("parse sensors for crop config")?;
    log_line(&format!(
        "sensors: {} total, {} crop-eligible",
        sensors.as_array().map(|a| a.len()).unwrap_or(0),
        crop_sensors.len()
    ));
    if crop_sensors.is_empty() {
        println!("no crop-eligible sensors; writing reference image only");
    }

    let sensor_names = sensor_names_by_id(&sensors);
    let native = NativeDimensions { width, height };
    for (i, sensor) in crop_sensors.iter().enumerate() {
        let color = sensor_color(i);
        let points = sensor.points();
        let poly_px: Vec<(i32, i32)> = points
            .iter()
            .map(|p| (p.x.round() as i32, p.y.round() as i32))
            .collect();
        draw_closed_polyline(&mut canvas, &poly_px, color, 2);

        let Some(crop) =
            polygon_to_crop(&asset_id, sensor.sensor_id(), points, native)
        else {
            println!("sensor {}: polygon_to_crop skipped", sensor.sensor_id());
            continue;
        };
        let wf = width as f64;
        let hf = height as f64;
        let x0 = (crop.left * wf).round() as i32;
        let y0 = (crop.top * hf).round() as i32;
        let x1 = (crop.right * wf).round() as i32;
        let y1 = (crop.bottom * hf).round() as i32;
        draw_rect(
            &mut canvas,
            x0,
            y0,
            x1,
            y1,
            Rgba([255, 255, 255, 255]),
            3,
        );
        draw_rect(&mut canvas, x0, y0, x1, y1, color, 1);
        let label = sensor_names
            .get(sensor.sensor_id())
            .map(String::as_str)
            .unwrap_or_else(|| sensor.sensor_id());
        draw_sensor_label(&mut canvas, x0, y0, x1, label, color);
        println!(
            "sensor {} model={} bbox norm ({:.4},{:.4})–({:.4},{:.4}) px ({x0},{y0})–({x1},{y1})",
            sensor.sensor_id(),
            sensor.model(),
            crop.left,
            crop.top,
            crop.right,
            crop.bottom,
        );
    }

    DynamicImage::ImageRgba8(canvas)
        .save(&out)
        .with_context(|| format!("write png {}", out.display()))?;
    log_line(&format!("wrote {}", out.display()));
    Ok(())
}

/// Wrap API sensor list in the same shape as an `asset-config` gate message.
fn crop_sensors_for_asset(
    asset_id: &str,
    sensors: &serde_json::Value,
) -> anyhow::Result<Vec<CropSensorConfig>> {
    let gate: AssetConfigGatePayload = serde_json::from_value(serde_json::json!({
        "asset_config": {
            asset_id: { "sensors": sensors }
        }
    }))?;
    let mut crop_config = HashMap::new();
    load_crop_config_from_gate(&mut crop_config, &gate);
    Ok(crop_config.remove(asset_id).unwrap_or_default())
}

fn parse_cli_args() -> (bool, PathBuf) {
    let mut clear_token_cache = false;
    let mut out = None;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--clear-token-cache" | "--invalidate-token-cache" => clear_token_cache = true,
            other if !other.starts_with('-') => out = Some(PathBuf::from(other)),
            other => log_line(&format!("ignoring unknown argument: {other}")),
        }
    }
    (
        clear_token_cache,
        out.unwrap_or_else(|| PathBuf::from("polygon_to_crop_viz.png")),
    )
}

fn should_invalidate_token_cache_from_env() -> bool {
    matches!(
        env::var("VSAAS_INVALIDATE_TOKEN_CACHE").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}

fn log_line(msg: &str) {
    eprintln!("[polygon_to_crop_viz] {msg}");
}

fn redact_secret(secret: &str) -> String {
    if secret.len() <= 12 {
        return "<redacted>".to_string();
    }
    format!("{}…{}", &secret[..8], &secret[secret.len() - 4..])
}

struct VsaasClient {
    api_base: String,
    session: String,
}

impl VsaasClient {
    fn new(api_base: &str, session: &str) -> Self {
        Self {
            api_base: api_base.trim_end_matches('/').to_string(),
            session: session.to_string(),
        }
    }

    fn sensors_with_current_state(&self, asset_id: &str) -> anyhow::Result<serde_json::Value> {
        self.get_json(
            &format!("Assets/{asset_id}/sensors/withCurrentState"),
            &[],
        )
    }

    fn download_reference_jpeg(&self, asset_id: &str) -> anyhow::Result<Vec<u8>> {
        let container = self.get_json(&format!("Assets/{asset_id}/container"), &[])?;
        let (name, datasource_name) = parse_background(&container)?;
        log_line(&format!("background file={name} datasource={datasource_name}"));
        let path = format!("Assets/{asset_id}/container/download/{name}");
        self.get_bytes(
            &path,
            &[
                ("property", "background"),
                ("datasourceName", datasource_name.as_str()),
            ],
        )
    }

    fn get_json(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> anyhow::Result<serde_json::Value> {
        let url = format!("{}/{}", self.api_base, path.trim_start_matches('/'));
        log_line(&format!("GET {url}{}", query_string_for_log(query, &self.session)));
        let mut req = ureq::get(&url)
            .config()
            .http_status_as_error(false)
            .build()
            .header("X-API-Key", &self.session)
            .header("Accept", "application/json")
            .query("access_token", &self.session);
        for (k, v) in query {
            req = req.query(k, v);
        }
        let mut res = req.call().with_context(|| format!("GET {url}"))?;
        ensure_http_ok(path, res.status().as_u16(), res.body_mut())?;
        res.body_mut()
            .read_json()
            .with_context(|| format!("GET {path} json"))
    }

    fn get_bytes(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Vec<u8>> {
        let url = format!("{}/{}", self.api_base, path.trim_start_matches('/'));
        log_line(&format!("GET {url}{}", query_string_for_log(query, &self.session)));
        let mut req = ureq::get(&url)
            .config()
            .http_status_as_error(false)
            .build()
            .header("X-API-Key", &self.session)
            .query("access_token", &self.session);
        for (k, v) in query {
            req = req.query(k, v);
        }
        let mut res = req.call().with_context(|| format!("GET {url}"))?;
        ensure_http_ok(path, res.status().as_u16(), res.body_mut())?;
        res.body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .with_context(|| format!("GET {path} bytes"))
    }
}

fn parse_background(container: &serde_json::Value) -> anyhow::Result<(String, String)> {
    let bg = container
        .pointer("/_background")
        .or_else(|| container.pointer("/background"))
        .ok_or_else(|| anyhow::anyhow!("container missing _background"))?;
    let name = bg
        .get("name")
        .and_then(|n| n.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("background missing name"))?
        .to_string();
    let datasource_name = bg
        .get("datasourceName")
        .and_then(|d| d.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_DATASOURCE_NAME)
        .to_string();
    Ok((name, datasource_name))
}

fn query_string_for_log(query: &[(&str, &str)], session: &str) -> String {
    let mut parts = vec![format!("access_token={}", redact_secret(session))];
    parts.extend(query.iter().map(|(k, v)| format!("{k}={v}")));
    format!("?{}", parts.join("&"))
}

fn read_error_body(body: &mut ureq::Body) -> String {
    body.with_config()
        .limit(ERROR_BODY_LIMIT)
        .read_to_string()
        .unwrap_or_else(|e| format!("<failed to read body: {e}>"))
}

fn status_hint(status: u16) -> &'static str {
    match status {
        401 => " (unauthorized: invalid or expired session; re-run or clear cache)",
        403 => " (forbidden: API key/session lacks scope for this route or asset tenant)",
        404 => " (not found: wrong asset id, file name, or API base URL?)",
        _ => "",
    }
}

fn ensure_http_ok(path: &str, status: u16, body: &mut ureq::Body) -> anyhow::Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let body = read_error_body(body);
    let preview = if body.len() > 512 {
        format!("{}…", &body[..512])
    } else {
        body
    };
    bail!(
        "GET {path} → HTTP {status}{}{}",
        status_hint(status),
        if preview.trim().is_empty() {
            String::new()
        } else {
            format!("\n  {preview}")
        }
    );
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    asset_id: Option<String>,
    api_key: Option<String>,
    session_token: Option<String>,
    session_expires_at: Option<String>,
}

impl Cache {
    fn path() -> PathBuf {
        if let Ok(dir) = env::var("XDG_CACHE_HOME") {
            return PathBuf::from(dir).join("vsaas-polygon-to-crop-viz.json");
        }
        env::var("HOME")
            .map(|h| PathBuf::from(h).join(".cache/vsaas-polygon-to-crop-viz.json"))
            .unwrap_or_else(|_| PathBuf::from(".vsaas-polygon-to-crop-viz.json"))
    }

    fn load() -> anyhow::Result<Self> {
        let path = Self::path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(&path)?;
        Ok(serde_json::from_str(&data).unwrap_or_default())
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self)?;
        write_private(&path, data.as_bytes())?;
        Ok(())
    }

    fn invalidate_session(&mut self) {
        self.session_token = None;
        self.session_expires_at = None;
    }

    /// Remove session token fields from the on-disk cache (keeps asset id and API key).
    fn invalidate_session_cache() -> anyhow::Result<()> {
        let path = Self::path();
        if !path.exists() {
            return Ok(());
        }
        let mut cache = Self::load()?;
        cache.invalidate_session();
        if cache.asset_id.is_none() && cache.api_key.is_none() {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        } else {
            cache.save()?;
        }
        Ok(())
    }

    fn session_token_for(&mut self, api_base: &str, api_key: &str) -> anyhow::Result<String> {
        if let Some(token) = env::var("VSAAS_SESSION_TOKEN").ok().filter(|t| !t.is_empty()) {
            log_line("using VSAAS_SESSION_TOKEN from environment");
            return Ok(token);
        }
        if api_key.starts_with("aks_") {
            log_line("API key looks like a session token (aks_…); using directly");
            return Ok(api_key.to_string());
        }
        if let (Some(token), Some(exp)) = (&self.session_token, &self.session_expires_at)
            && session_still_valid(exp)
        {
            log_line(&format!("reusing cached session (expires {exp})"));
            return Ok(token.clone());
        }
        let (token, expires_at, scope) = exchange_api_key(api_base, api_key)?;
        if let Some(scope) = scope {
            log_line(&format!("auth scope: {scope}"));
        }
        self.session_token = Some(token.clone());
        self.session_expires_at = Some(expires_at);
        self.save()?;
        Ok(token)
    }
}

fn session_still_valid(expires_at: &str) -> bool {
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(expires_at) else {
        return false;
    };
    let now = chrono::Utc::now();
    let exp = parsed.with_timezone(&chrono::Utc);
    exp > now + chrono::Duration::from_std(SESSION_REFRESH_SKEW).unwrap_or_default()
}

fn exchange_api_key(
    api_base: &str,
    api_key: &str,
) -> anyhow::Result<(String, String, Option<String>)> {
    let base = api_base.trim_end_matches('/');
    let url = format!("{base}/ApiKeys/auth");
    log_line(&format!("auth: POST {url} (api key {})", redact_secret(api_key)));
    let mut res = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send_json(serde_json::json!({ "apiKey": api_key }))
        .with_context(|| format!("auth: POST {url} (transport)"))?;
    ensure_http_ok("ApiKeys/auth", res.status().as_u16(), res.body_mut())?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AuthResponse {
        token: String,
        expires_at: Option<String>,
        scope: Option<String>,
    }
    let body: AuthResponse = res
        .body_mut()
        .read_json()
        .context("auth: parse JSON from ApiKeys/auth")?;
    let expires = body
        .expires_at
        .unwrap_or_else(|| (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
    log_line(&format!("auth ok: session expires {expires}"));
    Ok((body.token, expires, body.scope))
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(bytes)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, bytes).map(|_| ())
    }
}

fn prompt_or_cached(
    label: &str,
    env: Option<String>,
    cached: Option<&str>,
    secret: bool,
) -> anyhow::Result<String> {
    if let Some(v) = env.filter(|s| !s.is_empty()) {
        return Ok(v);
    }
    if let Some(v) = cached.filter(|s| !s.is_empty()) {
        if secret {
            println!("{label} (cached; Enter to reuse, or paste a new key)");
        } else {
            println!("{label} [{v}] (Enter to keep)");
        }
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        let line = line.trim();
        if line.is_empty() {
            return Ok(v.to_string());
        }
        return Ok(line.to_string());
    }
    print!("{label}: ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let line = line.trim();
    if line.is_empty() {
        bail!("{label} required");
    }
    Ok(line.to_string())
}

fn sensor_names_by_id(sensors: &serde_json::Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(list) = sensors.as_array() else {
        return out;
    };
    for sensor in list {
        let (Some(id), Some(name)) = (
            sensor.get("id").and_then(|v| v.as_str()),
            sensor.get("name").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        if !name.is_empty() {
            out.insert(id.to_string(), name.to_string());
        }
    }
    out
}

const GLYPH_W: i32 = 5;
const GLYPH_H: i32 = 7;
const LABEL_SCALE: i32 = 2;
const LABEL_PAD: i32 = 4;

/// 5×7 bitmap font: space, `-`, `.`, `0`–`9`, `A`–`Z` (uppercase only).
const GLYPHS: [u8; 273] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x04, 0x04, 0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e, 0x04, 0x0c, 0x04, 0x04,
    0x04, 0x04, 0x0e, 0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f, 0x0e, 0x11, 0x01, 0x06, 0x01, 0x11,
    0x0e, 0x11, 0x11, 0x11, 0x1f, 0x01, 0x01, 0x01, 0x1f, 0x10, 0x10, 0x1e, 0x01, 0x11, 0x0e, 0x0e,
    0x10, 0x10, 0x1e, 0x11, 0x11, 0x0e, 0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08, 0x0e, 0x11, 0x11,
    0x0e, 0x11, 0x11, 0x0e, 0x0e, 0x11, 0x11, 0x0f, 0x01, 0x01, 0x0e, 0x0e, 0x11, 0x11, 0x1f, 0x11,
    0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e, 0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e,
    0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e, 0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f, 0x1f, 0x10,
    0x10, 0x1e, 0x10, 0x10, 0x10, 0x0e, 0x11, 0x10, 0x16, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x11, 0x1f,
    0x11, 0x11, 0x11, 0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e, 0x07, 0x02, 0x02, 0x02, 0x02, 0x12,
    0x0c, 0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f, 0x11,
    0x11, 0x1f, 0x15, 0x11, 0x11, 0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11, 0x0e, 0x11, 0x11,
    0x11, 0x11, 0x11, 0x0e, 0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10, 0x0e, 0x11, 0x11, 0x11, 0x15, 0x12,
    0x0d, 0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11, 0x0f, 0x10, 0x10, 0x0e, 0x01, 0x11, 0x0e, 0x1f,
    0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x11,
    0x11, 0x11, 0x0a, 0x04, 0x11, 0x11, 0x11, 0x15, 0x1f, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04, 0x0a,
    0x11, 0x11, 0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04, 0x1f, 0x02, 0x04, 0x08, 0x10, 0x10, 0x1f,
];

fn normalize_label_char(c: char) -> char {
    let folded = match c {
        'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'A',
        'é' | 'è' | 'ê' | 'É' | 'È' | 'Ê' => 'E',
        'í' | 'ì' | 'Í' | 'Ì' => 'I',
        'ó' | 'ò' | 'ô' | 'Ó' | 'Ò' | 'Ô' => 'O',
        'ú' | 'ù' | 'Ú' | 'Ù' => 'U',
        'ñ' | 'Ñ' => 'N',
        'ç' | 'Ç' => 'C',
        other => other,
    };
    if folded.is_ascii_lowercase() {
        folded.to_ascii_uppercase()
    } else {
        folded
    }
}

fn glyph_index(c: char) -> Option<usize> {
    match c {
        ' ' => Some(0),
        '-' => Some(1),
        '.' => Some(2),
        '0'..='9' => Some(3 + (c as u8 - b'0') as usize),
        'A'..='Z' => Some(13 + (c as u8 - b'A') as usize),
        _ => None,
    }
}

fn ascii_text_width(text: &str, scale: i32) -> i32 {
    let step = (GLYPH_W + 1) * scale;
    let mut glyphs = 0i32;
    for c in text.chars() {
        let c = normalize_label_char(c);
        if glyph_index(c).is_some() {
            glyphs += 1;
        }
    }
    if glyphs == 0 {
        return 0;
    }
    glyphs * step - scale
}

fn draw_sensor_label(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    text: &str,
    accent: Rgba<u8>,
) {
    if text.is_empty() {
        return;
    }
    let scale = LABEL_SCALE;
    let text_w = ascii_text_width(text, scale);
    let text_h = GLYPH_H * scale;
    if text_w == 0 {
        return;
    }
    let box_w = text_w + LABEL_PAD * 2;
    let box_h = text_h + LABEL_PAD * 2;
    let img_w = img.width() as i32;
    let img_h = img.height() as i32;

    let anchor_x = x0.min(x1).max(0).min((img_w - box_w).max(0));
    let above = y0 - box_h - 2;
    let label_y = if above >= 0 {
        above
    } else {
        (y0 + 2).min((img_h - box_h).max(0))
    };

    let bg = Rgba([0, 0, 0, 200]);
    fill_rect(img, anchor_x, label_y, anchor_x + box_w, label_y + box_h, bg);
    draw_rect(img, anchor_x, label_y, anchor_x + box_w, label_y + box_h, accent, 1);

    let text_x = anchor_x + LABEL_PAD;
    let text_y = label_y + LABEL_PAD;
    draw_ascii_text(
        img,
        text_x,
        text_y,
        text,
        Rgba([255, 255, 255, 255]),
        scale,
    );
}

fn draw_ascii_text(img: &mut RgbaImage, mut x: i32, y: i32, text: &str, color: Rgba<u8>, scale: i32) {
    let step = (GLYPH_W + 1) * scale;
    for ch in text.chars() {
        let ch = normalize_label_char(ch);
        let Some(idx) = glyph_index(ch) else {
            continue;
        };
        let base = idx * 7;
        for row in 0..GLYPH_H {
            let bits = GLYPHS[base + row as usize];
            for col in 0..GLYPH_W {
                if bits & (1 << (4 - col)) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        put_pixel_solid(
                            img,
                            x + col * scale + dx,
                            y + row * scale + dy,
                            color,
                        );
                    }
                }
            }
        }
        x += step;
    }
}

fn put_pixel_solid(img: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if (0..w).contains(&x) && (0..h).contains(&y) {
        img.put_pixel(x as u32, y as u32, color);
    }
}

fn fill_rect(img: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba<u8>) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = x0.clamp(0, w);
    let y0 = y0.clamp(0, h);
    let x1 = x1.clamp(0, w);
    let y1 = y1.clamp(0, h);
    for y in y0..y1 {
        for x in x0..x1 {
            blend_pixel(img, x, y, color);
        }
    }
}

fn blend_pixel(img: &mut RgbaImage, x: i32, y: i32, fg: Rgba<u8>) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if !(0..w).contains(&x) || !(0..h).contains(&y) {
        return;
    }
    let bg = *img.get_pixel(x as u32, y as u32);
    let a = fg[3] as f32 / 255.0;
    let inv = 1.0 - a;
    let blend = |b: u8, f: u8| ((b as f32 * inv) + (f as f32 * a)).round() as u8;
    img.put_pixel(
        x as u32,
        y as u32,
        Rgba([
            blend(bg[0], fg[0]),
            blend(bg[1], fg[1]),
            blend(bg[2], fg[2]),
            blend(bg[3], fg[3]),
        ]),
    );
}

fn sensor_color(index: usize) -> Rgba<u8> {
    const PALETTE: [Rgba<u8>; 6] = [
        Rgba([70, 130, 220, 255]),
        Rgba([80, 200, 120, 255]),
        Rgba([240, 180, 50, 255]),
        Rgba([200, 90, 200, 255]),
        Rgba([240, 120, 80, 255]),
        Rgba([120, 220, 220, 255]),
    ];
    PALETTE[index % PALETTE.len()]
}

fn draw_closed_polyline(img: &mut RgbaImage, pts: &[(i32, i32)], color: Rgba<u8>, thickness: i32) {
    if pts.len() < 2 {
        return;
    }
    let n = pts.len();
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        draw_line(img, a.0, a.1, b.0, b.1, color, thickness);
    }
}

fn draw_rect(img: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba<u8>, t: i32) {
    draw_line(img, x0, y0, x1, y0, color, t);
    draw_line(img, x1, y0, x1, y1, color, t);
    draw_line(img, x1, y1, x0, y1, color, t);
    draw_line(img, x0, y1, x0, y0, color, t);
}

fn draw_line(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: Rgba<u8>,
    thickness: i32,
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut x = x0;
    let mut y = y0;
    loop {
        stamp_disk(img, x, y, thickness, color, w, h);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

fn stamp_disk(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, color: Rgba<u8>, w: i32, h: i32) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy > r * r {
                continue;
            }
            let x = cx + dx;
            let y = cy + dy;
            if (0..w).contains(&x) && (0..h).contains(&y) {
                img.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}
