use std::{io, ptr, slice};

use crate::provider::mcp_environment::McpEnvironment;
use base64::{Engine, engine::general_purpose::STANDARD};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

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

// The pipe address identifies a data directory. DPAPI also binds the payload to the
// Windows user who launched the CLI. The encrypted envelope only travels over local IPC.
fn transform(mut input: Vec<u8>, protect: bool) -> io::Result<Vec<u8>> {
    let blob = CRYPT_INTEGER_BLOB {
        cbData: input
            .len()
            .try_into()
            .map_err(|_| io::Error::other("Desktop environment is too large"))?,
        pbData: input.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input lives through the call. On success DPAPI owns the returned buffer
    // until we copy it and release it with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &blob,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let bytes = if output.cbData == 0 {
            Vec::new()
        } else {
            slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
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
