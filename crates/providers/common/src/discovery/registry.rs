use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};

use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
};

pub(super) fn paths() -> impl Iterator<Item = OsString> {
    [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (HKEY_CURRENT_USER, "Environment"),
    ]
    .into_iter()
    .filter_map(|(key, subkey)| read_path(key, subkey))
}

fn read_path(key: HKEY, subkey: &str) -> Option<OsString> {
    let subkey: Vec<_> = subkey.encode_utf16().chain([0]).collect();
    let name: Vec<_> = "Path\0".encode_utf16().collect();
    let mut bytes = 0;
    // SAFETY: Both names are terminated and a null data buffer requests the required size.
    let status = unsafe {
        RegGetValueW(
            key,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    // RegGetValueW expands REG_EXPAND_SZ to REG_SZ using the current environment.
    let mut value = vec![0_u16; (bytes as usize).div_ceil(size_of::<u16>())];
    // SAFETY: The names still live and the data buffer can hold at least `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            key,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|unit| *unit == 0)?;
    Some(OsString::from_wide(&value[..end]))
}
