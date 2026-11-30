//! Who is speaking. A [`Directory`] holds the users and the identities that point to them,
//! and turns an inbound message into a [`Principal`].

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UserId(String);

impl UserId {
    pub const GUEST: &'static str = "guest";

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn guest() -> Self {
        Self::new(Self::GUEST)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Member,
    Child,
    Guest,
}

/// Whether Clanky addresses someone informally (je, du, tu) or formally (u, Sie, vous).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Formality {
    #[default]
    Informal,
    Formal,
}

/// How sure Clanky is about who is speaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Assurance {
    /// Nothing is known.
    Unknown,
    /// The speaker said who they are, but nothing proves it.
    Claimed,
    /// Proven: local desktop session, PIN, or a paired device token.
    Verified,
}

/// The resolved speaker of one turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub user: UserId,
    pub role: Role,
    pub assurance: Assurance,
    pub display_name: String,
}

impl Principal {
    pub fn guest() -> Self {
        Self {
            user: UserId::guest(),
            role: Role::Guest,
            assurance: Assurance::Unknown,
            display_name: "Guest".into(),
        }
    }

    pub fn is_verified(&self) -> bool {
        self.assurance == Assurance::Verified
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    /// The user's name; empty when nobody has set it.
    pub display_name: String,
    pub role: Role,
    /// Never send this user's conversations to a cloud model.
    #[serde(default)]
    pub local_only: bool,
    /// What Clanky calls this user: a nickname or a title such as "sir".
    /// Empty uses the name.
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub formality: Formality,
}

/// Links an identity on a channel (a paired device, a chat account) to a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityLink {
    pub channel: String,
    pub external_id: String,
    pub user: UserId,
    pub assurance: Assurance,
}

#[derive(Default)]
struct Inner {
    users: HashMap<UserId, User>,
    links: Vec<IdentityLink>,
    /// Channels that run on this machine, e.g. "desktop". A message without a speaker
    /// on such a channel comes from the active local user.
    local_channels: Vec<String>,
    active_local: Option<UserId>,
}

#[derive(Default)]
pub struct Directory {
    inner: RwLock<Inner>,
}

impl Directory {
    /// A directory with one owner who is the active user on the given local channels.
    pub fn with_owner(owner: User, local_channels: &[&str]) -> Self {
        let dir = Self::default();
        {
            let mut inner = dir.inner.write().unwrap();
            inner.active_local = Some(owner.id.clone());
            inner.local_channels = local_channels.iter().map(|c| c.to_string()).collect();
            inner.users.insert(owner.id.clone(), owner);
        }
        dir
    }

    pub fn upsert_user(&self, user: User) {
        self.inner
            .write()
            .unwrap()
            .users
            .insert(user.id.clone(), user);
    }

    /// Everyone in the household, by display name.
    pub fn users(&self) -> Vec<User> {
        let mut users: Vec<User> = self.inner.read().unwrap().users.values().cloned().collect();
        users.sort_by_key(|u| u.display_name.to_lowercase());
        users
    }

    pub fn user(&self, id: &UserId) -> Option<User> {
        self.inner.read().unwrap().users.get(id).cloned()
    }

    /// Removes a user and every identity that points to them.
    pub fn remove_user(&self, id: &UserId) {
        let mut inner = self.inner.write().unwrap();
        inner.users.remove(id);
        inner.links.retain(|l| &l.user != id);
        if inner.active_local.as_ref() == Some(id) {
            inner.active_local = None;
        }
    }

    pub fn link(&self, link: IdentityLink) -> Result<(), String> {
        let mut inner = self.inner.write().unwrap();
        if !inner.users.contains_key(&link.user) {
            return Err(format!("unknown user \"{}\"", link.user));
        }
        inner
            .links
            .retain(|l| !(l.channel == link.channel && l.external_id == link.external_id));
        inner.links.push(link);
        Ok(())
    }

    /// Makes `user` the active speaker on local channels. Callers must verify the switch
    /// first (PIN or biometric); this only records the result.
    pub fn switch_local_user(&self, user: &UserId) -> Result<(), String> {
        let mut inner = self.inner.write().unwrap();
        if !inner.users.contains_key(user) {
            return Err(format!("unknown user \"{user}\""));
        }
        inner.active_local = Some(user.clone());
        Ok(())
    }

    /// Resolves the speaker of a message. Anything not recognised is the guest.
    pub fn resolve(&self, channel: &str, speaker: Option<&str>) -> Principal {
        let inner = self.inner.read().unwrap();
        let (user, assurance) = match speaker {
            None if inner.local_channels.iter().any(|c| c == channel) => {
                match &inner.active_local {
                    Some(u) => (u.clone(), Assurance::Verified),
                    None => return Principal::guest(),
                }
            }
            None => return Principal::guest(),
            Some(ext) => match inner
                .links
                .iter()
                .find(|l| l.channel == channel && l.external_id == ext)
            {
                Some(l) => (l.user.clone(), l.assurance),
                None => return Principal::guest(),
            },
        };
        match inner.users.get(&user) {
            Some(u) => Principal {
                user,
                role: u.role,
                assurance,
                display_name: u.display_name.clone(),
            },
            None => Principal::guest(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str, role: Role) -> User {
        User {
            id: UserId::new(id),
            display_name: id.to_uppercase(),
            role,
            local_only: false,
            address: String::new(),
            formality: Formality::Informal,
        }
    }

    #[test]
    fn resolves_local_linked_and_unknown_speakers() {
        let dir = Directory::with_owner(user("owner", Role::Owner), &["desktop"]);
        dir.upsert_user(user("kid", Role::Child));
        dir.link(IdentityLink {
            channel: "ios".into(),
            external_id: "device-1".into(),
            user: UserId::new("kid"),
            assurance: Assurance::Verified,
        })
        .unwrap();

        let local = dir.resolve("desktop", None);
        assert_eq!(
            (local.user.as_str(), local.assurance),
            ("owner", Assurance::Verified)
        );

        let kid = dir.resolve("ios", Some("device-1"));
        assert_eq!((kid.user.as_str(), kid.role), ("kid", Role::Child));

        assert_eq!(dir.resolve("ios", Some("device-2")), Principal::guest());
        assert_eq!(dir.resolve("ios", None), Principal::guest());
        assert!(dir
            .link(IdentityLink {
                channel: "ios".into(),
                external_id: "x".into(),
                user: UserId::new("nobody"),
                assurance: Assurance::Verified,
            })
            .is_err());
    }

    #[test]
    fn switching_and_removing_users() {
        let dir = Directory::with_owner(user("owner", Role::Owner), &["desktop"]);
        dir.upsert_user(user("partner", Role::Member));
        dir.switch_local_user(&UserId::new("partner")).unwrap();
        assert_eq!(dir.resolve("desktop", None).user.as_str(), "partner");
        dir.remove_user(&UserId::new("partner"));
        assert_eq!(dir.resolve("desktop", None), Principal::guest());
        assert!(dir.switch_local_user(&UserId::new("partner")).is_err());
    }
}
