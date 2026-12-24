//! What a static site cannot do: keep what visitors send, and run code.
//!
//! Both are Cargo features that are off by default, so the usual binary has
//! neither SQLite nor a WebAssembly runtime in it. The server knows them only
//! as [`hotfoil_server::Dynamic`].

#[cfg(feature = "forms")]
mod forms;
#[cfg(feature = "functions")]
mod functions;

#[cfg(feature = "forms")]
pub use forms::{Database, FormConfig, FormError};
#[cfg(feature = "functions")]
pub use functions::{FunctionConfig, FunctionError, Runtime};
