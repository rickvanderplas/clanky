//! The owner's profile: their name, what Clanky calls them, and how formally.
//! It lives in the agent settings, so it syncs to the owner's other devices.

use crate::identity::{Directory, Formality, Role, User, UserId};
use clanky_core::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Empty when the owner has not given one.
    pub name: String,
    /// A nickname or title such as "sir"; empty uses the name.
    pub address: String,
    pub formality: Formality,
}

/// A change from the settings window; `None` leaves a field as it is.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProfileUpdate {
    pub name: Option<String>,
    pub address: Option<String>,
    pub formality: Option<Formality>,
}

/// The owner as a [`User`], from the settings.
pub fn owner(settings: &Settings) -> User {
    let p = read(settings);
    User {
        id: UserId::new("owner"),
        display_name: p.name,
        role: Role::Owner,
        local_only: false,
        address: p.address,
        formality: p.formality,
    }
}

fn read(settings: &Settings) -> Profile {
    Profile {
        name: settings.get("owner_name", String::new()).trim().to_string(),
        address: settings
            .get("owner_address", String::new())
            .trim()
            .to_string(),
        formality: settings.get("owner_formality", Formality::default()),
    }
}

pub struct ProfileService {
    settings: Settings,
    directory: Arc<Directory>,
}

impl ProfileService {
    pub fn new(settings: Settings, directory: Arc<Directory>) -> Self {
        Self {
            settings,
            directory,
        }
    }

    pub fn view(&self) -> Profile {
        read(&self.settings)
    }

    /// Saves the change and applies it to the next reply.
    pub fn update(&self, change: ProfileUpdate) -> Result<Profile, String> {
        let mut data = self.settings.snapshot();
        for (key, value) in [
            ("owner_name", change.name),
            ("owner_address", change.address),
        ] {
            if let Some(v) = value {
                data.insert(key.into(), Value::String(v.trim().to_string()));
            }
        }
        if let Some(f) = change.formality {
            data.insert(
                "owner_formality".into(),
                serde_json::to_value(f).map_err(|e| e.to_string())?,
            );
        }
        self.settings.replace(data).map_err(|e| e.to_string())?;
        self.refresh();
        Ok(self.view())
    }

    /// Copies the profile into the directory. Call it when the settings changed elsewhere.
    pub fn refresh(&self) {
        let mut user = owner(&self.settings);
        if let Some(current) = self.directory.user(&user.id) {
            user.local_only = current.local_only;
        }
        self.directory.upsert_user(user);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_core::MemoryStore as SettingsMemory;

    #[test]
    fn update_reaches_the_directory() {
        let settings = Settings::load("agent", Arc::new(SettingsMemory::default())).unwrap();
        let directory = Arc::new(Directory::with_owner(owner(&settings), &["desktop"]));
        assert_eq!(
            directory.user(&UserId::new("owner")).unwrap().display_name,
            ""
        );

        let profiles = ProfileService::new(settings.clone(), directory.clone());
        let view = profiles
            .update(ProfileUpdate {
                name: Some(" Rick ".into()),
                address: Some("sir".into()),
                formality: Some(Formality::Formal),
            })
            .unwrap();
        assert_eq!(view.name, "Rick");
        assert_eq!(settings.get("owner_formality", String::new()), "formal");

        let user = directory.user(&UserId::new("owner")).unwrap();
        assert_eq!(
            (
                user.display_name.as_str(),
                user.address.as_str(),
                user.formality
            ),
            ("Rick", "sir", Formality::Formal)
        );
    }
}
