mod asset_detection_plan;

use anyhow::bail;
use asset_detection_plan::{
    AssetConfigGatePayload, AssetDetectionPlan, CropSensorConfig, FrameDetectionPlan,
    NativeDimensions, build_detection_plan, load_crop_config_from_gate,
};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use image::{ImageReader, codecs::jpeg, imageops::FilterType};
use log::{debug, error, info, warn};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    env,
    io::Cursor,
    mem, process,
    str::FromStr,
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use structopt::StructOpt;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError},
    task::JoinHandle,
    time,
};
use url::Url;
use xedge::{SIGINT, SIGTERM};
use xompass_object_detection::{
    AsyncDetectorMut, Detection,
    detectors::{
        Grpc, Jukebox,
        grpc::GrpcConfig,
        jukebox::{JukeboxConfig, JpgBytes, composite_instructions},
    },
};

#[derive(StructOpt)]
struct Opt {
    #[structopt(short = "t", long, help = "timeout for grpc in secs")]
    grpc_timeout_s: u64,
    #[structopt(
        long,
        help = "timeout for retrieving token in secs",
        default_value = "10"
    )]
    token_timeout_s: u64,
    #[structopt(
        long,
        help = "vsaas bridge api base url",
        default_value = "https://bridge.xompass.com"
    )]
    bridge_base: String,
    #[structopt(long, help = "credential id @ vsaas.ai")]
    token_from_credential: Option<String>,
    #[structopt(long, help = "one or more grpc urls")]
    grpc_url: Vec<Url>,
    #[structopt(long, help = "how many inputs can be processed concurrently")]
    backpressure: usize,
    #[structopt(flatten)]
    input_process_config: InputProcessConfig,
    #[structopt(
        long,
        alias = "xedge-auth",
        help = "authenticate with xedge credentials"
    )]
    xedge_authentication: bool,
    #[structopt(
        long,
        help = "model alias for the full-frame JukeDetect instruction when sensor crops are active"
    )]
    default_jukebox_model: Option<String>,
}

impl Opt {
    fn is_valid(&self) -> bool {
        if self.backpressure == 0 {
            eprintln!("backpressure: must be > 0");
            return false;
        }
        if self.grpc_url.is_empty() {
            eprintln!("grpc_url: must define at least 1");
            return false;
        }
        true
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum InputTimestamp {
    Epoch(i64),
    Chrono(DateTime<Utc>),
}

impl InputTimestamp {
    fn to_epoch(&self) -> i64 {
        match self {
            InputTimestamp::Epoch(epoch) => *epoch,
            InputTimestamp::Chrono(dt) => dt.timestamp_millis(),
        }
    }
}

#[derive(Deserialize)]
struct InputPayload {
    ts: InputTimestamp,
    asset_id: String,
}

#[derive(Serialize)]
struct Frame {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize)]
struct Datum {
    class: String,
    probability: f64,
    frame: Frame,
}

#[derive(Debug)]
struct RelativeBbox;

impl Datum {
    fn try_from_detection(detection: Detection) -> Result<Datum, RelativeBbox> {
        let bbox = detection.bbox;
        if bbox.relative {
            return Err(RelativeBbox);
        }
        let frame = Frame {
            x: (bbox.left + bbox.width / 2.) as u32,
            y: (bbox.top + bbox.height / 2.) as u32,
            w: bbox.width as u32,
            h: bbox.height as u32,
        };
        Ok(Datum {
            class: detection.class.into_owned(),
            frame,
            probability: detection.prob,
        })
    }

    fn resize_frame(&mut self, (width_ratio, height_ratio): (f32, f32)) {
        self.frame.x = (self.frame.x as f32 * width_ratio) as u32;
        self.frame.w = (self.frame.w as f32 * width_ratio) as u32;
        self.frame.y = (self.frame.y as f32 * height_ratio) as u32;
        self.frame.h = (self.frame.h as f32 * height_ratio) as u32;
    }
}

#[derive(Serialize)]
struct OutputPayload<'a> {
    ts: i64,
    asset_id: &'a str,
    path: &'a str,
    data: Vec<Datum>,
}

#[derive(thiserror::Error, Debug)]
enum ValidationError {
    #[error("Image: {0}")]
    Image(#[from] image::ImageError),
    #[error("IO: {0}")]
    IO(#[from] std::io::Error),
    #[error("Task: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("Resize filter type: {0}")]
    Filter(String),
    #[error("Image already target size")]
    AlreadyTargetSize,
}

struct ValidatedInput {
    data: Bytes,
    imfrom: usize,
    json: InputPayload,
}

impl ValidatedInput {
    fn image(&self) -> &[u8] {
        &self.data[self.imfrom..]
    }

    async fn resized_image(
        &self,
        ImageShape(width, height): ImageShape,
        resize_filter_type: FilterType,
    ) -> Result<(Cow<'_, [u8]>, Option<(f32, f32)>), ValidationError> {
        let reader = ImageReader::new(Cursor::new(self.image().to_vec())).with_guessed_format()?;
        let res = tokio::task::spawn_blocking(move || {
            let decoded_image = reader.decode()?;
            let (original_width, original_height) = (decoded_image.width(), decoded_image.height());
            let resized_image = if original_width != width || original_height != height {
                decoded_image.resize_exact(width, height, resize_filter_type)
            } else {
                return Err(ValidationError::AlreadyTargetSize);
            };

            let mut img_bytes: Vec<u8> = vec![];
            jpeg::JpegEncoder::new(&mut img_bytes).encode(
                resized_image.as_bytes(),
                resized_image.width(),
                resized_image.height(),
                resized_image.color().into(),
            )?;
            Ok((
                Cow::Owned(img_bytes),
                Some((
                    original_width as f32 / resized_image.width() as f32,
                    original_height as f32 / resized_image.height() as f32,
                )),
            ))
        })
        .await?;
        if matches!(res, Err(ValidationError::AlreadyTargetSize)) {
            log::debug!("Image already target size, using original");
            Ok((Cow::Borrowed(self.image()), None))
        } else {
            res
        }
    }
}

fn validated_input(data: Bytes) -> Option<ValidatedInput> {
    let (imfrom, json) = {
        let (jsonb, imageb) = xompassutil::json_meta(&data)?;
        if imageb.is_empty() {
            error!("dropping input: empty image");
            return None;
        }
        let json: InputPayload = serde_json::from_slice(jsonb)
            .map_err(|e| error!("Invalid json metadata: {e:?}"))
            .ok()?;
        (jsonb.len(), json)
    };
    Some(ValidatedInput { data, imfrom, json })
}

fn jpeg_dimensions(image: &[u8]) -> Result<NativeDimensions, image::ImageError> {
    let reader = ImageReader::new(Cursor::new(image)).with_guessed_format()?;
    let size = reader.into_dimensions()?;
    Ok(NativeDimensions {
        width: size.0,
        height: size.1,
    })
}

/// Returns `true` when dimensions were newly cached for `asset_id`.
///
/// NOTE: The first image per `asset_id` runs header decode on the main loop via
/// `spawn_blocking`. Many assets appearing at once can delay other gate handling briefly.
async fn cache_asset_dimensions(
    dimensions: &mut HashMap<String, NativeDimensions>,
    asset_id: &str,
    image: &[u8],
) -> Result<bool, image::ImageError> {
    if dimensions.contains_key(asset_id) {
        return Ok(false);
    }
    let image_bytes = image.to_vec();
    let dims = tokio::task::spawn_blocking(move || jpeg_dimensions(&image_bytes))
        .await
        .expect("jpeg dimension decode task panicked")?;
    dimensions.insert(asset_id.to_string(), dims);
    Ok(true)
}

struct DetectionPlanningState {
    /// First JPEG `(W, H)` per `asset_id` for normalizing sensor polygons. Out of scope to
    /// handle mid-run resolution changes: zone `parameters.points` are absolute pixels for a
    /// fixed frame size; a new size would invalidate the polygon in asset-config anyway.
    dimensions: HashMap<String, NativeDimensions>,
    crop_config: HashMap<String, Vec<CropSensorConfig>>,
    pending_dimensions: HashSet<String>,
    plan: Arc<AssetDetectionPlan>,
}

impl DetectionPlanningState {
    fn new() -> Self {
        Self {
            dimensions: HashMap::new(),
            crop_config: HashMap::new(),
            pending_dimensions: HashSet::new(),
            plan: Arc::new(AssetDetectionPlan::default()),
        }
    }

    fn rebuild_plan(&mut self, default_jukebox_model: Option<&str>) {
        let (plan, pending) = build_detection_plan(
            &self.crop_config,
            &self.dimensions,
            default_jukebox_model,
        );
        self.pending_dimensions = pending;
        self.plan = Arc::new(plan);
    }

    fn apply_asset_config(
        &mut self,
        payload: &AssetConfigGatePayload,
        default_jukebox_model: Option<&str>,
    ) -> usize {
        let count = load_crop_config_from_gate(&mut self.crop_config, payload);
        self.rebuild_plan(default_jukebox_model);
        count
    }
}

#[derive(Clone, Copy)]
struct ImageShape(u32, u32);

static MIN_DIM: LazyLock<u32> = LazyLock::new(|| match env::var("MIN_DIM") {
    Ok(d) => u32::from_str(&d).unwrap_or_else(|_| {
        log::warn!("Failed to parse MIN_DIM. Expected <u32> got {d}. Falling back to default (32)");
        32
    }),
    Err(_) => 32,
});

static MAX_DIM: LazyLock<u32> = LazyLock::new(|| match env::var("MAX_DIM") {
    Ok(d) => u32::from_str(&d).unwrap_or_else(|_| {
        log::warn!(
            "Failed to parse MAX_DIM. Expected <u32> got {d}. Falling back to default (3840)"
        );
        3840
    }),
    Err(_) => 3840,
});

impl FromStr for ImageShape {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut split = s.split(',');
        let error_msg = format!("Bad shape format, expected 'w,h' ('608,608'), got {s}");
        let w = split.next().ok_or_else(|| error_msg.clone())?;
        let h = split.next().ok_or_else(|| error_msg.clone())?;
        if split.next().is_some() {
            return Err(error_msg);
        }
        let w = u32::from_str(w).map_err(|e| e.to_string())?;
        let h = u32::from_str(h).map_err(|e| e.to_string())?;
        if !(*MIN_DIM..=*MAX_DIM).contains(&w) || !(*MIN_DIM..=*MAX_DIM).contains(&h) {
            return Err(format!(
                "Invalid shape.  {} <= w | h <= {}. Note: min/max values can be overwritten with env vars MIN_DIM/MAX_DIM",
                *MIN_DIM, *MAX_DIM
            ));
        }
        Ok(ImageShape(w, h))
    }
}

#[derive(Clone, Copy)]
enum FilterTypeArg {
    Nearest,
    Triangle,
    CatmullRom,
    Gaussian,
    Lanczos3,
}

impl FromStr for FilterTypeArg {
    type Err = ValidationError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "nearest" => Ok(FilterTypeArg::Nearest),
            "triangle" => Ok(FilterTypeArg::Triangle),
            "catmullrom" => Ok(FilterTypeArg::CatmullRom),
            "gaussian" => Ok(FilterTypeArg::Gaussian),
            "lanczos3" => Ok(FilterTypeArg::Lanczos3),
            _ => Err(ValidationError::Filter(
                "Invalid, options are 'nearest', 'triangle', 'catmullrom', 'gaussian', 'lanczos3'"
                    .to_string(),
            )),
        }
    }
}

impl From<FilterTypeArg> for FilterType {
    fn from(value: FilterTypeArg) -> Self {
        match value {
            FilterTypeArg::Nearest => FilterType::Nearest,
            FilterTypeArg::Triangle => FilterType::Triangle,
            FilterTypeArg::CatmullRom => FilterType::CatmullRom,
            FilterTypeArg::Gaussian => FilterType::Gaussian,
            FilterTypeArg::Lanczos3 => FilterType::Lanczos3,
        }
    }
}
#[derive(StructOpt, Clone, Copy)]
struct InputProcessConfig {
    #[structopt(
        long,
        help = "move license plate detections to dedicated sink 'isolated-license-plates'"
    )]
    isolate_license_plates: bool,
    #[structopt(long, help = "shape to resize image before sending to detect")]
    resize_to: Option<ImageShape>,
    #[structopt(
        long,
        help = "resize algorithm to use, options are 'nearest', 'triangle', 'catmullrom', 'gaussian', 'lanczos3'",
        default_value = "triangle"
    )]
    resize_filter_type: FilterTypeArg,
}

struct ProcessInputParams {
    timeout: Duration,
    grpc: Grpc,
    jukebox: Jukebox,
    writer: xedge::Writer,
    detection_plan: Arc<AssetDetectionPlan>,
    input_process_config: InputProcessConfig,
}

async fn process_input(
    input: ValidatedInput,
    _permit: OwnedSemaphorePermit,
    ProcessInputParams {
        timeout,
        mut grpc,
        mut jukebox,
        writer,
        detection_plan,
        input_process_config:
            InputProcessConfig {
                isolate_license_plates,
                resize_to,
                resize_filter_type,
            },
    }: ProcessInputParams,
) {
    let (jpg_bytes, resize_ratios) = match resize_to {
        Some(shape) => {
            let (img_bytes, ratios) =
                match input.resized_image(shape, resize_filter_type.into()).await {
                    Ok(res) => res,
                    Err(e) => {
                        log::warn!("Failed to resize image, falling back to original: {e}");
                        (Cow::Borrowed(input.image()), None)
                    }
                };
            (JpgBytes(img_bytes.to_vec()), ratios)
        }
        None => (JpgBytes(input.image().to_vec()), None),
    };
    let frame_plan = detection_plan
        .by_asset
        .get(&input.json.asset_id)
        .cloned()
        .unwrap_or_default();

    if matches!(frame_plan, FrameDetectionPlan::DetectSkipCrops) {
        warn!(
            "asset {}: per-sensor crops skipped; set --default-jukebox-model for JukeDetect",
            input.json.asset_id
        );
    }

    let start = Instant::now();
    let detections = match frame_plan {
        FrameDetectionPlan::Detect | FrameDetectionPlan::DetectSkipCrops => {
            match time::timeout(timeout, grpc.detect(jpg_bytes)).await {
                Ok(Ok(detections)) => Some(detections),
                Ok(Err(grpc_error)) => {
                    error!("grpc: {grpc_error:?}");
                    None
                }
                Err(_timeout) => {
                    error!("grpc: timeout");
                    None
                }
            }
        }
        FrameDetectionPlan::JukeDetect { instructions } => {
            let request = composite_instructions(jpg_bytes, instructions);
            match time::timeout(timeout, jukebox.detect(request)).await {
                Ok(Ok(detections)) => Some(detections),
                Ok(Err(grpc_error)) => {
                    error!("grpc juke_detect: {grpc_error:?}");
                    None
                }
                Err(_timeout) => {
                    error!("grpc juke_detect: timeout");
                    None
                }
            }
        }
    };

    if let Some(detections) = detections {
        let request_t = start.elapsed();
        let post = Instant::now();
        let mut transformed: Vec<_> = match detections
            .into_iter()
            .map(Datum::try_from_detection)
            .collect::<Result<_, _>>()
        {
            Ok(t) => t,
            Err(e) => {
                error!("transform detections: {e:#?}");
                return;
            }
        };
        if let Some(ratios) = resize_ratios {
            transformed.iter_mut().for_each(|d| d.resize_frame(ratios));
        }
        let mut plate_detections = Vec::new();
        if isolate_license_plates {
            plate_detections = transformed
                .extract_if(.., |datum| &datum.class == "license_plate")
                .collect();
        }
        let output = OutputPayload {
            ts: input.json.ts.to_epoch(),
            asset_id: &input.json.asset_id,
            // NOTE: backwards-compatible
            path: "",
            data: transformed,
        };
        match serde_json::to_vec(&output) {
            Ok(mut payload) => {
                payload.extend(input.image());
                if let Err(e) = writer.write("detections", &payload).await {
                    error!("mqtt: {e:?}");
                }
                info!(
                    "grpc request={request_t:?} postprocess={:?}",
                    post.elapsed()
                );
            }
            Err(e) => error!("output serialize: {e:?}"),
        }
        if !plate_detections.is_empty() {
            let output = OutputPayload {
                ts: input.json.ts.to_epoch(),
                asset_id: &input.json.asset_id,
                // NOTE: backwards-compatible
                path: "",
                data: plate_detections,
            };

            match serde_json::to_vec(&output) {
                Ok(mut payload) => {
                    payload.extend(input.image());
                    if let Err(e) = writer.write("isolated-license-plates", &payload).await {
                        error!("mqtt: {e:?}");
                    }
                }
                Err(e) => error!("output serialize: {e:?}"),
            }
        }
    }
}

fn retrieve_token(
    credential_id: &str,
    device_token: &str,
    timeout: Duration,
    bridge_base: &str,
) -> anyhow::Result<String> {
    let sep = if bridge_base.ends_with("/") { "" } else { "/" };
    let url = format!("{bridge_base}{sep}api/Credentials");
    let filter = format!(r#"{{ "where": {{ "identifier": "{credential_id}" }} }}"#);
    info!("GET {url}");
    let mut req = ureq::get(url)
        .query("filter", filter)
        .header("device_token", device_token)
        .config()
        .timeout_global(Some(timeout))
        .http_status_as_error(true)
        .build()
        .call()?;
    #[derive(Deserialize)]
    struct Content {
        token: String,
    }
    #[derive(Deserialize)]
    struct Credential {
        content: Content,
    }
    let mut credentials: Vec<Credential> = req.body_mut().read_json()?;
    if credentials.is_empty() {
        bail!("credentials: no credential found with id {credential_id}");
    } else if credentials.len() > 1 {
        bail!("credentials: too many credentials found with id {credential_id}");
    } else {
        Ok(mem::take(&mut credentials[0].content.token))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let opt = Opt::from_args();
    if !opt.is_valid() {
        process::exit(1)
    }
    let mut token = None;
    if let Some(credential_id) = opt.token_from_credential {
        let Ok(device_token) = env::var("XEDGE_DEVICE_TOKEN") else {
            eprintln!("missing XEDGE_DEVICE_TOKEN");
            process::exit(1);
        };
        token = match retrieve_token(
            &credential_id,
            &device_token,
            Duration::from_secs(opt.token_timeout_s),
            &opt.bridge_base,
        ) {
            Ok(token) => Some(token),
            Err(e) => {
                error!("retrieve_token: {e:?}");
                process::exit(1)
            }
        };
    }
    log::info!("xedge v{}", xedge::version());
    let mut module = xedge::Module::from_env_with_signals([SIGINT, SIGTERM])
        .expect("xedge env vars should be set");
    let mut running_tasks: Vec<JoinHandle<()>> = vec![];
    let backpressure = Arc::new(Semaphore::new(opt.backpressure));
    let config = GrpcConfig {
        url: opt.grpc_url.clone(),
        // NOTE: netsize is used only for method netsize, which is not used by Grpc.
        // If resize feature is to be added, this should be changed.
        // This is independent from --resize-to added in this client
        netsize: (0, 0),
        token: token.clone(),
        xedge_auth: opt.xedge_authentication,
    };
    let grpc = match Grpc::from_config(&config) {
        Ok(grpc) => grpc,
        Err(e) => {
            error!("grpc create: {e:?}");
            process::exit(1);
        }
    };
    let juke_config = JukeboxConfig {
        url: opt.grpc_url.clone(),
        token: token.clone(),
        xedge_auth: opt.xedge_authentication,
    };
    let jukebox = match Jukebox::from_config(&juke_config) {
        Ok(jukebox) => jukebox,
        Err(e) => {
            error!("jukebox create: {e:?}");
            process::exit(1);
        }
    };
    let mut planning = DetectionPlanningState::new();
    let default_jukebox_model = opt.default_jukebox_model.as_deref();
    loop {
        // clean running task registry of all finished ones
        running_tasks.retain(|task| !task.is_finished());
        match module.next_event().await {
            xedge::Event::IncomingParameters(_) => {}
            xedge::Event::IncomingGate(gate, data) => {
                if gate == "asset-config" {
                    match serde_json::from_slice::<AssetConfigGatePayload>(&data) {
                        Ok(payload) => {
                            let count =
                                planning.apply_asset_config(&payload, default_jukebox_model);
                            debug!(
                                "asset-config applied to plan ({count} assets in message; {} pending dimensions)",
                                planning.pending_dimensions.len()
                            );
                        }
                        Err(e) => {
                            error!("asset-config parse: {e:?}");
                        }
                    }
                    continue;
                }
                if gate != "image" {
                    warn!("Unexpected gate '{gate}'; expected 'image' or 'asset-config'");
                    continue;
                }
                let permit = match backpressure.clone().try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(TryAcquireError::NoPermits) => {
                        warn!("droping input: backpressure");
                        continue;
                    }
                    Err(TryAcquireError::Closed) => unreachable!(),
                };
                let Some(input) = validated_input(data) else {
                    error!("dropping invalid input");
                    continue;
                };
                let asset_id = input.json.asset_id.clone();
                match cache_asset_dimensions(
                    &mut planning.dimensions,
                    &asset_id,
                    input.image(),
                )
                .await
                {
                    Ok(true) => planning.rebuild_plan(default_jukebox_model),
                    Ok(false) => {}
                    Err(e) => {
                        error!("jpeg dimensions for asset {asset_id}: {e:?}");
                        continue;
                    }
                }
                let detection_plan = planning.plan.clone();
                let task = tokio::spawn(process_input(
                    input,
                    permit,
                    ProcessInputParams {
                        timeout: Duration::from_secs(opt.grpc_timeout_s),
                        grpc: grpc.clone(),
                        jukebox: jukebox.clone(),
                        writer: module.writer(),
                        detection_plan,
                        input_process_config: opt.input_process_config,
                    },
                ));
                running_tasks.push(task);
            }
            xedge::Event::IncomingTypesink(_typesink, _payload) => {}
            xedge::Event::Signal(sig) => {
                if sig == SIGINT || sig == SIGTERM {
                    info!("Waiting on all running tasks");
                    for task in running_tasks {
                        // NOTE: ignore cancelled join error
                        if let Err(join_err) = task.await
                            && let Ok(reason) = join_err.try_into_panic()
                        {
                            std::panic::resume_unwind(reason);
                        }
                    }
                    break;
                }
            }
        }
    }
}
