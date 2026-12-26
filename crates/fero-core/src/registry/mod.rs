//! Registry module: dual `.fero/` + `.agent/` scanner, FTS5 indexer, lazy loader.

pub mod indexer;
pub mod loader;
pub mod scanner;
pub mod watcher;

pub use indexer::{CapabilityIndexer, CapabilityRegistry, LoadedSkill};
pub use scanner::{CapabilityScanner, DiscoveredCapability};
pub use watcher::CapabilityWatcher;
