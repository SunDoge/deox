//! C translation is shared by the standalone generator and the Deox driver.
//! Clang runs only when the selected declarations need to be regenerated.
pub mod header;

pub struct Package {
    pub namespace: String,
    pub target: String,
    pub source: String,
    pub manifest: serde_json::Value,
    pub count: usize,
}
