//! Host-side library for the Ulanzi D200X: stock vendor HID protocol plus the
//! deckd configuration channel. Used by the CLI and the configurator GUI.

pub mod autostart;
pub mod bridge;
pub mod device;
pub mod monitors;
pub mod protocol;

pub use device::Deck;
pub use protocol::*;
