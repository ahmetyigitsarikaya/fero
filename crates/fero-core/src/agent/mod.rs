//! Modular agent runtime components (unified tool execution, recovery tracking, and library client).

pub mod client;
pub mod recovery;
pub mod tool_executor;

pub use client::{AgentHandle, AgentLaunchBuilder};
pub use recovery::{EditLoopAction, RecoveryTracker, SoftCutAction, StallAction};
pub use tool_executor::{ExecutionScope, UnifiedToolExecutor};
