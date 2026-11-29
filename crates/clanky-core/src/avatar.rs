//! Decides how Clanky looks for each status. The UI layer only draws what
//! [`AvatarService::view`] returns.

use crate::sprites::SpriteManifest;
use crate::status::{Status, StatusService};
use crate::{Context, Module, ModuleError};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

/// Everything the UI needs to draw one animation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpriteView {
    /// Image URL relative to the UI's asset root.
    pub src: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub frames: u32,
    pub fps: f32,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub columns: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvatarView {
    pub status: Status,
    pub label: &'static str,
    /// `None` means: no sprites available, draw the placeholder.
    pub sprite: Option<SpriteView>,
}

pub struct AvatarService {
    manifest: Option<SpriteManifest>,
    asset_base: String,
    status: Arc<StatusService>,
}

impl AvatarService {
    pub fn new(
        manifest: Option<SpriteManifest>,
        asset_base: impl Into<String>,
        status: Arc<StatusService>,
    ) -> Self {
        Self {
            manifest,
            asset_base: asset_base.into(),
            status,
        }
    }

    pub fn has_sprites(&self) -> bool {
        self.manifest.is_some()
    }

    /// View for the current status; a missing animation falls back to "idle".
    pub fn view(&self) -> AvatarView {
        self.view_for(self.status.current())
    }

    pub fn view_for(&self, status: Status) -> AvatarView {
        let sprite = self.manifest.as_ref().and_then(|m| {
            m.pick(&[status.id(), "idle"]).map(|(_, a)| SpriteView {
                src: format!("{}{}", self.asset_base, a.src),
                frame_width: m.frame_width,
                frame_height: m.frame_height,
                frames: a.frames,
                fps: m.fps_of(a),
                looping: a.looping,
                columns: a.columns,
            })
        });
        AvatarView {
            status,
            label: status.label(),
            sprite,
        }
    }
}

/// Loads the sprite manifest at `manifest_path` (if any) and provides [`AvatarService`].
/// A missing or invalid manifest is not an error: the UI then shows the placeholder.
pub struct AvatarModule {
    manifest_path: Option<PathBuf>,
    asset_base: String,
    /// Why the manifest was not used, if it wasn't.
    pub manifest_error: Option<String>,
}

impl AvatarModule {
    /// `asset_base` is the UI URL prefix of the sprite images, e.g. "sprites/clanky/".
    pub fn new(manifest_path: Option<PathBuf>, asset_base: impl Into<String>) -> Self {
        Self {
            manifest_path,
            asset_base: asset_base.into(),
            manifest_error: None,
        }
    }
}

impl Module for AvatarModule {
    fn id(&self) -> &'static str {
        "avatar"
    }
    fn name(&self) -> &'static str {
        "Avatar"
    }
    fn depends_on(&self) -> &'static [&'static str] {
        &["status"]
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let manifest = match &self.manifest_path {
            None => None,
            Some(path) => match std::fs::read_to_string(path)
                .map_err(|e| format!("{}: {e}", path.display()))
                .and_then(|text| SpriteManifest::parse(&text))
            {
                Ok(m) => Some(m),
                Err(e) => {
                    self.manifest_error = Some(e);
                    None
                }
            },
        };
        let status = ctx.require::<StatusService>()?;
        ctx.provide(Arc::new(AvatarService::new(
            manifest,
            self.asset_base.clone(),
            status,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EventBus;
    use std::time::Duration;

    #[test]
    fn falls_back_to_idle_and_placeholder() {
        let status = Arc::new(StatusService::new(EventBus::new(), Duration::from_secs(3)));
        let manifest = SpriteManifest::parse(
            r#"{"id":"t","frameWidth":96,"frameHeight":96,"fps":60,
                "animations":{"idle":{"src":"idle.png","frames":4},"needs_you":{"src":"waiting.png","frames":8,"columns":4}}}"#,
        )
        .unwrap();
        let svc = AvatarService::new(Some(manifest), "sprites/t/", status.clone());

        status.set(Status::NeedsYou);
        let v = svc.view();
        assert_eq!(v.label, "Needs you");
        assert_eq!(v.sprite.unwrap().src, "sprites/t/waiting.png");
        assert_eq!(
            svc.view_for(Status::Writing).sprite.unwrap().src,
            "sprites/t/idle.png"
        );

        let empty = AvatarService::new(None, "", status);
        assert!(empty.view().sprite.is_none());
    }
}
