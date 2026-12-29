//! Server-side MCP operations independent of the orchestration runtime.
use ice_code_mcp::{Error, Result};

pub mod forge;
pub mod github;

pub fn text<'a>(value: &'a str, name: &str, max: usize) -> Result<&'a str> {
    let value = value.trim();
    if value.is_empty() || value.encode_utf16().count() > max {
        return Err(Error::invalid(format!(
            "{name} must be nonempty and at most {max} characters"
        )));
    }
    Ok(value)
}
