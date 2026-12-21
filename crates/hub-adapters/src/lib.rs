//! AgentHub harness adapters.
pub mod claude;
pub mod traits;
pub use claude::ClaudeAdapter;
pub use traits::*;
