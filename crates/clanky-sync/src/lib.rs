//! Sync across devices (ADR 0004).
//!
//! [`Hub`] holds the rules of Clanky's own server: pairing, device tokens, rights, and
//! the order of changes. [`Client`] is what a device runs: push its outbox, pull what
//! is new, apply it. The wire format is plain JSON over HTTP; see [`protocol`].

pub mod client;
pub mod hub;
pub mod protocol;

pub use client::{Client, ClientError, SyncReport};
pub use hub::{Device, Hub, HubError};
