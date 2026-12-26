//! Registry module: dual `.fero/` + `.agent/` scanner, FTS5 indexer, lazy loader.

pub mod indexer;
pub mod loader;
pub mod scanner;
pub mod skill_index;
pub mod watcher;

pub use indexer::{CapabilityIndexer, CapabilityRegistry, LoadedSkill};
pub use scanner::{CapabilityScanner, DiscoveredCapability};
pub use skill_index::{SkillIndex, SkillIndexEntry, SkillMatch};
pub use watcher::CapabilityWatcher;
