//! Serves compiled sites from memory.
//!
//! Requests are answered from an immutable route table, never by joining a URL
//! onto a filesystem path. Phase 1 adds the dev server.
