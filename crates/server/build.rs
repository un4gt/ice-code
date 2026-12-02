//! Release installers distribute a single executable. Serve the same web build
//! from it as a developer would serve with --web-dir.
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            let key = path
                .strip_prefix(root)
                .map_err(io::Error::other)?
                .to_str()
                .ok_or_else(|| io::Error::other("Non-UTF-8 web asset path"))?
                .replace('\\', "/");
            files.push((key, path));
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-env-changed=ICE_WEB_DIST");
    println!("cargo:rerun-if-changed=build.rs");
    let mut files = Vec::new();
    if let Some(root) = env::var_os("ICE_WEB_DIST") {
        let root = PathBuf::from(root).canonicalize()?;
        if !fs::metadata(root.join("index.html"))?.is_file() {
            return Err(io::Error::other(
                "ICE_WEB_DIST must contain an index.html file",
            ));
        }
        println!("cargo:rerun-if-changed={}", root.display());
        collect(&root, &root, &mut files)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Missing OUT_DIR"))?;
    let mut manifest = fs::File::create(PathBuf::from(out).join("web_assets.rs"))?;
    writeln!(manifest, "&[")?;
    for (name, path) in files {
        writeln!(manifest, "({name:?}, include_bytes!({path:?})),")?;
    }
    writeln!(manifest, "]")
}
