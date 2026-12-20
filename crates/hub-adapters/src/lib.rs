//! AgentHub harness adapters.
pub mod claude;
pub mod codex;
pub mod traits;
pub use claude::ClaudeAdapter;
pub use codex::CodexAdapter;
pub use traits::*;
