use std::{
    io, mem,
    path::{Path, PathBuf},
};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

pub(super) struct Listener {
    endpoint: PathBuf,
    pending: NamedPipeServer,
}

impl Listener {
    pub(super) fn bind(endpoint: &Path) -> io::Result<Self> {
        let pending = create_instance(endpoint, true)?;
        Ok(Self {
            endpoint: endpoint.to_owned(),
            pending,
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.pending.connect().await?;
        // Keep the pipe available while the caller handles this connection.
        let next = create_instance(&self.endpoint, false)?;
        Ok(mem::replace(&mut self.pending, next))
    }
}

fn create_instance(endpoint: &Path, first: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .create(endpoint)
}

pub(super) async fn connect(endpoint: &Path) -> io::Result<NamedPipeClient> {
    ClientOptions::new().open(endpoint)
}

// The pipe address identifies a data directory. DPAPI also binds the payload to the
// Windows user who launched the CLI. The encrypted envelope only travels over local IPC.
pub(crate) fn transform(mut input: Vec<u8>, protect: bool) -> io::Result<Vec<u8>> {
    use std::{ptr, slice};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    let blob = CRYPT_INTEGER_BLOB {
        cbData: input
            .len()
            .try_into()
            .map_err(|_| io::Error::other("Local IPC payload is too large"))?,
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
