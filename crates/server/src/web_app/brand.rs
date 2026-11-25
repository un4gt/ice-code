use std::path::Path;

macro_rules! asset {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/brand/public/",
            $name
        ))
        .as_slice()
    };
}

pub(super) fn asset(path: &Path) -> Option<(&'static str, &'static [u8])> {
    Some(match path.to_str()? {
        "favicon.ico" => ("image/vnd.microsoft.icon", asset!("favicon.ico")),
        "favicon-16x16.png" => ("image/png", asset!("favicon-16x16.png")),
        "favicon-32x32.png" => ("image/png", asset!("favicon-32x32.png")),
        "apple-touch-icon.png" => ("image/png", asset!("apple-touch-icon.png")),
        "icon-192x192.png" => ("image/png", asset!("icon-192x192.png")),
        "icon-512x512.png" => ("image/png", asset!("icon-512x512.png")),
        "ice-code-icon.svg" => ("image/svg+xml", asset!("ice-code-icon.svg")),
        "manifest.webmanifest" => ("application/manifest+json", asset!("manifest.webmanifest")),
        _ => return None,
    })
}
