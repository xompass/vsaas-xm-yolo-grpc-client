//! Per-asset `Detect` vs `JukeDetect` routing (ADR 0002).
//!
//! `AssetDetectionPlan` is **immutable**; [`build_detection_plan`] builds a snapshot from
//! crop config + cached frame dimensions. Each `asset-config` gate message (xm-asset-sync
//! sink) replaces [`load_crop_config_from_gate`].

use log::{debug, warn};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use xompass_object_detection::detectors::jukebox::{CompositeInstruction, Crop};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeDimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default)]
pub enum FrameDetectionPlan {
    #[default]
    Detect,
    /// Crops are configured but `--default-jukebox-model` was unset at plan build (§2.5).
    DetectSkipCrops,
    JukeDetect {
        /// Crop instructions sorted by `sensor_id`, then the full-frame instruction last.
        instructions: Vec<CompositeInstruction>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct AssetDetectionPlan {
    by_asset: HashMap<String, FrameDetectionPlan>,
}

impl AssetDetectionPlan {
    pub fn frame_plan_for_asset(&self, asset_id: &str) -> FrameDetectionPlan {
        self.by_asset
            .get(asset_id)
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub struct CropSensorConfig {
    sensor_id: String,
    model: String,
    points: Vec<Point>,
}

impl CropSensorConfig {
    pub fn sensor_id(&self) -> &str {
        &self.sensor_id
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }
}

#[derive(Deserialize)]
pub struct AssetConfigGatePayload {
    asset_config: HashMap<String, RawAssetConfig>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAssetConfig {
    #[serde(default)]
    sensors: Vec<RawSensor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSensor {
    id: String,
    #[serde(default)]
    enabled: bool,
    current_state: Option<RawCurrentState>,
    extended_properties: Option<ExtendedProperties>,
    parameters: Option<SensorParameters>,
}

/// Sensor `extendedProperties` (ADR §2.1); unknown keys are preserved via flatten.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtendedProperties {
    crop: Option<CropSettings>,
    /// Unknown `extendedProperties` keys (not read).
    #[serde(flatten)]
    #[expect(dead_code)]
    other: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CropSettings {
    #[serde(default = "default_true")]
    enabled: bool,
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurrentState {
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Deserialize)]
struct SensorParameters {
    #[serde(default)]
    points: Vec<Point>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

fn default_true() -> bool {
    true
}

/// Replace `crop_config` from one xm-asset-sync `asset-config` snapshot.
pub fn load_crop_config_from_gate(
    crop_config: &mut HashMap<String, Vec<CropSensorConfig>>,
    payload: &AssetConfigGatePayload,
) -> usize {
    crop_config.clear();
    for (asset_id, raw) in &payload.asset_config {
        let crop_sensors = collect_crop_sensors(asset_id, &raw.sensors);
        if !crop_sensors.is_empty() {
            crop_config.insert(asset_id.clone(), crop_sensors);
        }
    }
    payload.asset_config.len()
}

/// Build a new plan. Returns asset ids that have crop config but no cached dimensions yet.
pub fn build_detection_plan(
    crop_config: &HashMap<String, Vec<CropSensorConfig>>,
    dimensions: &HashMap<String, NativeDimensions>,
    default_jukebox_model: Option<&str>,
) -> (AssetDetectionPlan, HashSet<String>) {
    let mut pending_dimensions = HashSet::new();
    let mut by_asset = HashMap::new();
    let default_model = default_jukebox_model.filter(|m| !m.is_empty());

    for (asset_id, sensors) in crop_config {
        let Some(native) = dimensions.get(asset_id) else {
            pending_dimensions.insert(asset_id.clone());
            debug!(
                "asset {asset_id}: crop config pending frame dimensions from image gate"
            );
            continue;
        };

        let mut crop_instructions: Vec<CompositeInstruction> = Vec::new();
        for sensor in sensors {
            let Some(crop) =
                polygon_to_crop(asset_id, &sensor.sensor_id, &sensor.points, *native)
            else {
                continue;
            };
            debug!(
                "asset {asset_id} sensor {} crop bbox normalized: left={:.4} top={:.4} right={:.4} bottom={:.4} model={}",
                sensor.sensor_id,
                crop.left,
                crop.top,
                crop.right,
                crop.bottom,
                sensor.model,
            );
            crop_instructions.push(CompositeInstruction {
                crop: Some(crop),
                model: sensor.model.clone(),
            });
        }

        let frame_plan = match default_model {
            Some(full_model) => {
                let mut instructions = crop_instructions;
                instructions.push(CompositeInstruction {
                    crop: None,
                    model: full_model.to_string(),
                });
                FrameDetectionPlan::JukeDetect { instructions }
            }
            None => FrameDetectionPlan::DetectSkipCrops,
        };
        by_asset.insert(asset_id.clone(), frame_plan);
    }

    (AssetDetectionPlan { by_asset }, pending_dimensions)
}

fn collect_crop_sensors(asset_id: &str, sensors: &[RawSensor]) -> Vec<CropSensorConfig> {
    let mut out = Vec::new();
    for sensor in sensors {
        if !sensor_enabled(sensor) {
            continue;
        }
        let Some(crop) = sensor
            .extended_properties
            .as_ref()
            .and_then(|ext| ext.crop.as_ref())
            .filter(|crop| crop.enabled)
        else {
            continue;
        };
        let Some(model) = crop.model.as_ref().filter(|m| !m.is_empty()) else {
            warn!(
                "asset {asset_id} sensor {}: crop enabled but model missing; skipping instruction",
                sensor.id
            );
            continue;
        };
        let model = model.clone();
        let points = sensor
            .parameters
            .as_ref()
            .map(|p| p.points.clone())
            .unwrap_or_default();
        out.push(CropSensorConfig {
            sensor_id: sensor.id.clone(),
            model,
            points,
        });
    }
    out.sort_by(|a, b| a.sensor_id.cmp(&b.sensor_id));
    out
}

fn sensor_enabled(sensor: &RawSensor) -> bool {
    if !sensor.enabled {
        return false;
    }
    sensor
        .current_state
        .as_ref()
        .is_none_or(|st| st.enabled)
}

pub fn polygon_to_crop(
    asset_id: &str,
    sensor_id: &str,
    points: &[Point],
    NativeDimensions { width, height }: NativeDimensions,
) -> Option<Crop> {
    if points.len() < 3 {
        warn!(
            "asset {asset_id} sensor {sensor_id}: crop needs >= 3 points; skipping"
        );
        return None;
    }
    let (w, h) = (width as f64, height as f64);
    if w <= 0. || h <= 0. {
        warn!(
            "asset {asset_id} sensor {sensor_id}: invalid frame dimensions {width}x{height}"
        );
        return None;
    }
    let xmin = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let ymin = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let xmax = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let ymax = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    let left = (xmin / w).clamp(0., 1.);
    let top = (ymin / h).clamp(0., 1.);
    let right = (xmax / w).clamp(0., 1.);
    let bottom = (ymax / h).clamp(0., 1.);
    if left >= right || top >= bottom {
        warn!(
            "asset {asset_id} sensor {sensor_id}: degenerate crop bbox; skipping"
        );
        return None;
    }
    Some(Crop {
        left,
        top,
        right,
        bottom,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_crop_from_polygon() {
        let points = vec![
            Point { x: 100., y: 50. },
            Point { x: 300., y: 50. },
            Point { x: 300., y: 150. },
        ];
        let crop = polygon_to_crop(
            "a",
            "s",
            &points,
            NativeDimensions {
                width: 1000,
                height: 500,
            },
        )
        .unwrap();
        assert!((crop.left - 0.1).abs() < 1e-6);
        assert!((crop.top - 0.1).abs() < 1e-6);
        assert!((crop.right - 0.3).abs() < 1e-6);
        assert!((crop.bottom - 0.3).abs() < 1e-6);
    }

    fn fixture_crop_config() -> HashMap<String, Vec<CropSensorConfig>> {
        let json = serde_json::json!({
            "asset_config": {
                "asset-1": {
                    "sensors": [{
                        "id": "s1",
                        "enabled": true,
                        "extendedProperties": { "crop": { "model": "coco" } },
                        "parameters": {
                            "points": [
                                { "x": 0, "y": 0 },
                                { "x": 100, "y": 0 },
                                { "x": 100, "y": 100 }
                            ]
                        }
                    }]
                }
            }
        });
        let payload: AssetConfigGatePayload = serde_json::from_value(json).unwrap();
        let mut crop_config = HashMap::new();
        load_crop_config_from_gate(&mut crop_config, &payload);
        crop_config
    }

    #[test]
    fn juke_when_default_model_set() {
        let crop_config = fixture_crop_config();
        let mut dimensions = HashMap::new();
        dimensions.insert(
            "asset-1".to_string(),
            NativeDimensions {
                width: 200,
                height: 200,
            },
        );
        let (plan, pending) = build_detection_plan(&crop_config, &dimensions, Some("full"));
        assert!(pending.is_empty());
        match plan.by_asset.get("asset-1").cloned().unwrap_or_default() {
            FrameDetectionPlan::JukeDetect { instructions } => {
                assert_eq!(instructions.len(), 2);
                assert!(instructions[0].crop.is_some());
                assert!(instructions[1].crop.is_none());
                assert_eq!(instructions[1].model, "full");
            }
            _ => panic!("expected juke"),
        }
    }

    #[test]
    fn fallback_without_default_model() {
        let crop_config = fixture_crop_config();
        let mut dimensions = HashMap::new();
        dimensions.insert(
            "asset-1".to_string(),
            NativeDimensions {
                width: 100,
                height: 100,
            },
        );
        let (plan, _) =
            build_detection_plan(&crop_config, &dimensions, None);
        assert!(matches!(
            plan.by_asset.get("asset-1").cloned().unwrap_or_default(),
            FrameDetectionPlan::DetectSkipCrops
        ));
    }

    #[test]
    fn crop_config_replaced_not_merged() {
        let mut crop_config = fixture_crop_config();
        assert!(crop_config.contains_key("asset-1"));
        let json = serde_json::json!({
            "asset_config": {
                "asset-2": {
                    "sensors": [{
                        "id": "s2",
                        "enabled": true,
                        "extendedProperties": { "crop": { "model": "other" } },
                        "parameters": {
                            "points": [
                                { "x": 0, "y": 0 },
                                { "x": 1, "y": 0 },
                                { "x": 1, "y": 1 }
                            ]
                        }
                    }]
                }
            }
        });
        let payload: AssetConfigGatePayload = serde_json::from_value(json).unwrap();
        load_crop_config_from_gate(&mut crop_config, &payload);
        assert!(!crop_config.contains_key("asset-1"));
        assert_eq!(crop_config.len(), 1);
        assert_eq!(crop_config["asset-2"][0].model, "other");
    }

    #[test]
    fn extended_properties_extra_keys_flattened() {
        let json = serde_json::json!({
            "asset_config": {
                "asset-1": {
                    "sensors": [{
                        "id": "s1",
                        "enabled": true,
                        "extendedProperties": {
                            "crop": { "model": "coco" },
                            "unrelated": true
                        },
                        "parameters": {
                            "points": [
                                { "x": 0, "y": 0 },
                                { "x": 10, "y": 0 },
                                { "x": 10, "y": 10 }
                            ]
                        }
                    }]
                }
            }
        });
        let payload: AssetConfigGatePayload = serde_json::from_value(json).unwrap();
        let mut crop_config = HashMap::new();
        load_crop_config_from_gate(&mut crop_config, &payload);
        assert_eq!(crop_config["asset-1"].len(), 1);
        assert_eq!(crop_config["asset-1"][0].model, "coco");
    }

    #[test]
    fn pending_without_dimensions() {
        let crop_config = fixture_crop_config();
        let dimensions = HashMap::new();
        let (plan, pending) = build_detection_plan(&crop_config, &dimensions, Some("full"));
        assert!(pending.contains("asset-1"));
        assert!(matches!(
            plan.by_asset.get("asset-1").cloned().unwrap_or_default(),
            FrameDetectionPlan::Detect
        ));
    }
}