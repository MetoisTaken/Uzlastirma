//! DOCX ve PDF üretimi.

pub mod dom;
pub mod embedded_pdf;
pub mod fit;
pub mod parity;
pub mod pdf;
pub mod service;
pub mod tokens;

pub use fit::{fit_offers, fit_reports, PageFit};
pub use pdf::{PdfConversionResult, PdfConverter};
pub use service::{DocxTemplateService, DocumentResult};
pub use tokens::TokenMap;
