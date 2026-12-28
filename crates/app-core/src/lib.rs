//! Application workflow state and use cases (the former MainViewModel + Application services),
//! kept free of UI dependencies so the Slint layer stays thin.

pub mod controller;
pub mod doc_perf;
pub mod updater;
mod errors;
mod publish;

pub use controller::*;
pub use errors::sanitize_log_detail;

// Re-exported for the UI crate.
pub use uzlastirma_documents::tokens::turkish_lower;
