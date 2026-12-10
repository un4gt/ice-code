#[cfg(any(windows, test))]
use std::fs;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

use sha2::{Digest, Sha256};

pub(crate) const MAGIC: &[u8; 8] = b"ICESETUP";
pub(crate) const FORMAT_VERSION: u32 = 1;
pub(crate) const TRAILER_LEN: u64 = 64;
const MAX_VERSION_LEN: usize = 256;
const COPY_BUF_LEN: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PayloadMeta {
    pub(crate) version: String,
    pub(crate) offset: u64,
    pub(crate) len: u64,
    pub(crate) sha256: [u8; 32],
}

#[cfg(any(windows, test))]
pub(crate) fn read_metadata(bundle_path: &Path) -> io::Result<PayloadMeta> {
    let mut file = File::open(bundle_path)?;
    read_metadata_from_file(&mut file)
}

pub(crate) fn verify_payload(bundle_path: &Path) -> io::Result<PayloadMeta> {
    let mut file = File::open(bundle_path)?;
    let meta = read_metadata_from_file(&mut file)?;
    file.seek(SeekFrom::Start(meta.offset))?;
    let digest = hash_stream(&mut file, meta.len, None)?;
    if digest != meta.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded installer payload failed SHA-256 verification",
        ));
    }
    Ok(meta)
}

#[cfg(any(windows, test))]
pub(crate) fn extract_payload(bundle_path: &Path, destination: &Path) -> io::Result<PayloadMeta> {
    let mut source = File::open(bundle_path)?;
    let meta = read_metadata_from_file(&mut source)?;
    source.seek(SeekFrom::Start(meta.offset))?;

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut output = File::create(destination)?;
    let digest = match hash_stream(&mut source, meta.len, Some(&mut output)) {
        Ok(digest) => digest,
        Err(error) => {
            drop(output);
            let _ = fs::remove_file(destination);
            return Err(error);
        }
    };
    output.flush()?;
    if digest != meta.sha256 {
        drop(output);
        let _ = fs::remove_file(destination);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded installer payload failed SHA-256 verification",
        ));
    }
    Ok(meta)
}

fn read_metadata_from_file(file: &mut File) -> io::Result<PayloadMeta> {
    let file_len = file.metadata()?.len();
    if file_len < TRAILER_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Installer binary is missing embedded Velopack payload trailer",
        ));
    }

    file.seek(SeekFrom::End(-(TRAILER_LEN as i64)))?;
    let mut trailer = [0u8; TRAILER_LEN as usize];
    file.read_exact(&mut trailer)?;

    if &trailer[0..8] != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Installer binary does not contain an embedded Ice Code payload",
        ));
    }
    let format_version = read_u32_le(&trailer[8..12])?;
    if format_version != FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported embedded payload format version: {format_version}"),
        ));
    }
    let offset = read_u64_le(&trailer[12..20])?;
    let len = read_u64_le(&trailer[20..28])?;
    let version_len = usize::from(read_u16_le(&trailer[28..30])?);
    if version_len > MAX_VERSION_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded payload version length exceeds limit",
        ));
    }
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&trailer[32..64]);

    let metadata_tail = TRAILER_LEN + version_len as u64;
    let version_offset = file_len.checked_sub(metadata_tail).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded payload metadata exceeds file length",
        )
    })?;
    let payload_end = offset.checked_add(len).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded payload bounds overflow",
        )
    })?;
    if len == 0 || payload_end != version_offset {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded payload bounds do not match trailer",
        ));
    }

    file.seek(SeekFrom::Start(version_offset))?;
    let mut version_bytes = vec![0u8; version_len];
    file.read_exact(&mut version_bytes)?;
    let version = String::from_utf8(version_bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Embedded payload version is not valid UTF-8",
        )
    })?;

    Ok(PayloadMeta {
        version,
        offset,
        len,
        sha256,
    })
}

fn hash_stream(
    source: &mut File,
    mut remaining: u64,
    mut destination: Option<&mut File>,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; COPY_BUF_LEN];
    while remaining > 0 {
        let to_read = remaining.min(buffer.len() as u64) as usize;
        let read = source.read(&mut buffer[..to_read])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Unexpected end of embedded installer payload",
            ));
        }
        hasher.update(&buffer[..read]);
        if let Some(out) = destination.as_deref_mut() {
            out.write_all(&buffer[..read])?;
        }
        remaining -= read as u64;
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

fn read_u16_le(bytes: &[u8]) -> io::Result<u16> {
    let array: [u8; 2] = bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid trailer u16"))?;
    Ok(u16::from_le_bytes(array))
}

fn read_u32_le(bytes: &[u8]) -> io::Result<u32> {
    let array: [u8; 4] = bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid trailer u32"))?;
    Ok(u32::from_le_bytes(array))
}

fn read_u64_le(bytes: &[u8]) -> io::Result<u64> {
    let array: [u8; 8] = bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid trailer u64"))?;
    Ok(u64::from_le_bytes(array))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_bundle(
        stub: &[u8],
        payload: &[u8],
        version: &str,
        output: &Path,
    ) -> io::Result<[u8; 32]> {
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&Sha256::digest(payload));
        let mut file = File::create(output)?;
        file.write_all(stub)?;
        file.write_all(payload)?;
        file.write_all(version.as_bytes())?;
        file.write_all(MAGIC)?;
        file.write_all(&FORMAT_VERSION.to_le_bytes())?;
        file.write_all(&(stub.len() as u64).to_le_bytes())?;
        file.write_all(&(payload.len() as u64).to_le_bytes())?;
        file.write_all(&(version.len() as u16).to_le_bytes())?;
        file.write_all(&0u16.to_le_bytes())?;
        file.write_all(&digest)?;
        file.flush()?;
        Ok(digest)
    }

    #[test]
    fn roundtrip_metadata_verify_and_extract() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let bundle = dir.path().join("IceCode-win-Setup.exe");
        let extracted = dir.path().join("inner/Setup.exe");
        let stub = b"MZ-bootstrapper-prefix";
        let payload = b"MZ-velopack-setup-payload-0123456789";
        let digest = build_bundle(stub, payload, "0.1.0-nightly.20261209.1.1", &bundle)?;

        let meta = read_metadata(&bundle)?;
        assert_eq!(meta.version, "0.1.0-nightly.20261209.1.1");
        assert_eq!(meta.offset, stub.len() as u64);
        assert_eq!(meta.len, payload.len() as u64);
        assert_eq!(meta.sha256, digest);

        verify_payload(&bundle)?;
        extract_payload(&bundle, &extracted)?;
        assert_eq!(fs::read(&extracted)?, payload);
        Ok(())
    }

    #[test]
    fn corrupted_payload_is_rejected_and_temp_file_cleaned() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let bundle = dir.path().join("corrupt.exe");
        let extracted = dir.path().join("extracted.exe");
        build_bundle(b"STUB", b"PAYLOAD-DATA", "0.1.0", &bundle)?;

        let mut bytes = fs::read(&bundle)?;
        bytes[5] ^= 0xFF;
        fs::write(&bundle, bytes)?;

        assert!(verify_payload(&bundle).is_err());
        assert!(extract_payload(&bundle, &extracted).is_err());
        assert!(!extracted.exists());
        Ok(())
    }
}
