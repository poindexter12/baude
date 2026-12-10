//! Core session engine for baude: PTY management, the backend seam
//! (Claude Code, opencode) with per-session metadata, workspaces, state
//! persistence, and git worktree helpers. No UI dependencies —
//! shared by the `baude` TUI and the `bauded` daemon.

pub use vt100;

pub mod backend;
pub mod breadcrumbs;
pub mod bridge;
pub mod default_row;
pub mod folder_workspace;
pub mod git;
pub mod hook;
pub mod launch;
pub mod lifecycle;
pub mod marker;
pub mod meta;
pub mod migration;
pub mod permission;
pub mod persist;
pub mod pty;
pub mod removal;
pub mod repository;
pub mod session;
pub mod suppression;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod workspace;
pub mod worktree_scan;
