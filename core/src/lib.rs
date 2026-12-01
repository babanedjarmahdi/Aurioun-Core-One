//! Aurioun Core One.
//!
//! The Core understands a request, plans it, routes the work to Experts through the
//! Aurioun Component Protocol (ACP v1, JSON lines over stdio), verifies what comes back
//! and reports agreement, conflict or abstention. It never implements an Expert itself.

pub mod api;
pub mod config;
pub mod conversation;
pub mod engine;
pub mod error;
pub mod feedback;
pub mod hw;
pub mod logic;
pub mod manifest;
pub mod mcp;
pub mod openai;
pub mod memory;
pub mod models;
pub mod orchestrator;
pub mod osproc;
pub mod permissions;
pub mod planner;
pub mod registry;
pub mod router;
pub mod runtime;
pub mod schema;
pub mod sha256;
pub mod supervisor;
pub mod text;
pub mod understand;

pub use error::{CoreError, ErrorCode};

/// Version of the Core, compared against `compatibility.core` in manifests.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Highest ACP protocol version this Core speaks.
pub const PROTOCOL_VERSION: u64 = 1;
