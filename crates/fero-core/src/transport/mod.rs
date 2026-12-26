//! Transport module: cross-platform IPC + WebSocket + JSON-RPC dispatcher.

pub mod handler;
pub mod ipc;
mod transport_impl;
pub mod ws;

pub use handler::JsonRpcDispatcher;
pub use ipc::IpcServer;
pub use transport_impl::{TransportComponents, TransportManager};
pub use ws::WsServer;
