//! Sprite manifests (see docs/SPRITES-MANIFEST.md) and frame math.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpriteManifest {
    pub id: String,
    pub frame_width: u32,
    pub frame_height: u32,
    /// Default fps for animations without their own fps.
    #[serde(default)]
    pub fps: Option<f32>,
    pub animations: BTreeMap<String, AnimationSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationSpec {
    /// PNG strip or grid, relative to the manifest.
    pub src: String,
    pub frames: u32,
    #[serde(default)]
    pub fps: Option<f32>,
    #[serde(default = "default_true", rename = "loop")]
    pub looping: bool,
    /// Grid columns; `None` means a single row (strip).
    #[serde(default)]
    pub columns: Option<u32>,
}

fn default_true() -> bool {
    true
}

impl SpriteManifest {
    pub fn parse(json: &str) -> Result<Self, String> {
        let m: Self =
            serde_json::from_str(json).map_err(|e| format!("invalid sprite manifest: {e}"))?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<(), String> {
        let fail = |msg: String| Err(format!("invalid sprite manifest: {msg}"));
        if self.id.is_empty() {
            return fail("missing id".into());
        }
        if self.frame_width == 0 || self.frame_height == 0 {
            return fail("frameWidth and frameHeight must be positive".into());
        }
        if self.animations.is_empty() {
            return fail("no animations".into());
        }
        for (name, a) in &self.animations {
            if a.frames == 0 {
                return fail(format!("animation \"{name}\" has no frames"));
            }
            if self.fps_of(a).is_nan() || self.fps_of(a) <= 0.0 {
                return fail(format!("animation \"{name}\" has no fps (and no default)"));
            }
            if a.columns == Some(0) {
                return fail(format!("animation \"{name}\" has zero columns"));
            }
            if a.src.contains("..") || a.src.starts_with('/') {
                return fail(format!("animation \"{name}\" has an unsafe src"));
            }
        }
        Ok(())
    }

    pub fn fps_of(&self, a: &AnimationSpec) -> f32 {
        a.fps.or(self.fps).unwrap_or(0.0)
    }

    /// First animation that exists among `names`.
    pub fn pick<'a>(&'a self, names: &[&str]) -> Option<(&'a str, &'a AnimationSpec)> {
        names.iter().find_map(|n| {
            self.animations
                .get_key_value(*n)
                .map(|(k, v)| (k.as_str(), v))
        })
    }
}

/// Frame visible after `elapsed_ms`.
pub fn frame_at(elapsed_ms: f64, frames: u32, fps: f32, looping: bool) -> u32 {
    if frames <= 1 || elapsed_ms <= 0.0 {
        return 0;
    }
    let raw = (elapsed_ms * fps as f64 / 1000.0).floor() as u64;
    if looping {
        (raw % frames as u64) as u32
    } else {
        raw.min(frames as u64 - 1) as u32
    }
}

/// Top-left pixel of `frame` in the source image.
pub fn frame_origin(frame: u32, width: u32, height: u32, columns: Option<u32>) -> (u32, u32) {
    match columns {
        Some(c) if c > 0 => ((frame % c) * width, (frame / c) * height),
        _ => (frame * width, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "id": "clanky", "frameWidth": 96, "frameHeight": 96, "fps": 60,
        "animations": {
            "idle": { "src": "idle.png", "frames": 180, "columns": 12 },
            "done": { "src": "success.png", "frames": 30, "loop": false, "fps": 30 },
            "greeting": { "src": "greeting.png", "frames": 12 }
        }
    }"#;

    #[test]
    fn parses_and_validates() {
        let m = SpriteManifest::parse(MANIFEST).unwrap();
        assert_eq!(m.frame_width, 96);
        assert!(m.animations["idle"].looping);
        assert!(!m.animations["done"].looping);
        assert_eq!(m.fps_of(&m.animations["done"]), 30.0);
        assert_eq!(m.pick(&["writing", "idle"]).unwrap().0, "idle");

        let bad = MANIFEST.replace("\"fps\": 60,", "");
        assert!(SpriteManifest::parse(&bad).unwrap_err().contains("fps"));
        let bad = MANIFEST.replace("idle.png", "../secret.png");
        assert!(SpriteManifest::parse(&bad).unwrap_err().contains("unsafe"));
    }

    #[test]
    fn frame_math() {
        assert_eq!(frame_at(0.0, 60, 60.0, true), 0);
        assert_eq!(frame_at(500.0, 60, 60.0, true), 30);
        assert_eq!(frame_at(1500.0, 60, 60.0, true), 30);
        assert_eq!(frame_at(5000.0, 30, 60.0, false), 29);
        assert_eq!(frame_origin(3, 96, 96, None), (288, 0));
        assert_eq!(frame_origin(13, 96, 96, Some(12)), (96, 96));
    }
}
