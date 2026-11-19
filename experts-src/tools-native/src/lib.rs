//! tools: deterministic capabilities for the Core and every other component.
//!
//! - `datetime.resolve` spoken dates in Darija / Arabic / French / English
//! - `table.read`       CSV / JSON / XLSX from folders the user allowed
//! - `json.validate`    schema check and repair of model output

pub mod datetime;
pub mod jsonv;
pub mod table;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
