use std::io;

use crate::desktop_ipc::transform;
use crate::provider::mcp_environment::McpEnvironment;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) fn encode(environment: &McpEnvironment) -> io::Result<Option<String>> {
    if environment.0.is_empty() {
        return Ok(None);
    }
    Ok(Some(STANDARD.encode(transform(
        serde_json::to_vec(environment)?,
        true,
    )?)))
}

pub(super) fn decode(payload: &str) -> io::Result<McpEnvironment> {
    let bytes = STANDARD
        .decode(payload)
        .map_err(|_| io::Error::other("Invalid desktop environment envelope"))?;
    serde_json::from_slice(&transform(bytes, false)?)
        .map_err(|_| io::Error::other("Invalid desktop environment"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_preserves_only_an_intact_encrypted_environment() -> io::Result<()> {
        assert!(encode(&McpEnvironment::default())?.is_none());
        let sample = McpEnvironment([("EXAMPLE_TOKEN".into(), "fixture value".into())].into());
        assert!(!format!("{sample:?}").contains("fixture value"));
        let payload = encode(&sample)?.expect("nonempty environment");
        assert_eq!(decode(&payload)?, sample);
        let mut bytes = STANDARD.decode(payload).map_err(io::Error::other)?;
        assert!(!bytes.windows(13).any(|s| s == b"fixture value"));
        *bytes.last_mut().expect("DPAPI envelope") ^= 1;
        assert!(decode(&STANDARD.encode(bytes)).is_err());
        Ok(())
    }
}
