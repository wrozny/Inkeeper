//! Services that are set up on a server. Each kind has a module of its own: Minecraft and
//! websites. What both need from the machine is in `machine`.

pub mod backups;
pub mod curseforge;
pub mod machine;
pub mod minecraft;
pub mod options;
mod script;
pub mod update;
pub mod versions;
pub mod website;
