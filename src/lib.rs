//! clank@home: donate leftover AI subscription headroom to open source
//! projects that asked for it.
//!
//! The client never touches subscription credentials. It drives the donor's
//! own, already logged-in agent CLI inside a sandbox, and does all GitHub
//! writes itself so the agent never holds a token.

pub mod agent;
pub mod budget;
pub mod config;
pub mod demo;
pub mod deps;
pub mod forge;
pub mod git;
pub mod manifest;
pub mod outbox;
pub mod protocol;
pub mod proxy;
pub mod registry;
pub mod runner;
pub mod sandbox;
pub mod types;
pub mod work;
