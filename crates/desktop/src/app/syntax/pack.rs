use ice::http::{self, Client, Options};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tree_sitter::{Parser, WasmStore, wasmtime};
use tree_sitter_highlight::HighlightConfiguration;

use super::configuration;
use crate::app::backend;

const MAX_ARCHIVE: usize = 12 * 1024 * 1024;
const MAX_GRAMMAR: usize = 10 * 1024 * 1024;
const MAX_QUERY: usize = 256 * 1024;

pub(in crate::app) struct Package {
    pub(in crate::app) id: &'static str,
    pub(in crate::app) label: &'static str,
    pub(in crate::app) extensions: &'static [&'static str],
    pub(in crate::app) version: &'static str,
    npm: &'static str,
    sha256: &'static str,
    compiled: OnceLock<HighlightConfiguration>,
}

impl Package {
    const fn new(
        id: &'static str,
        label: &'static str,
        extensions: &'static [&'static str],
        version: &'static str,
        npm: &'static str,
        sha256: &'static str,
    ) -> Self {
        Self {
            id,
            label,
            extensions,
            version,
            npm,
            sha256,
            compiled: OnceLock::new(),
        }
    }

    pub(in crate::app) fn installed(&self, directory: &Path) -> bool {
        self.path(directory).is_file()
    }

    pub(in crate::app) async fn install(&'static self, directory: PathBuf) -> Result<(), String> {
        let archive = self.download().await.map_err(|error| error.to_string())?;
        backend::blocking(move || self.install_archive(&directory, &archive)).await
    }

    pub(in crate::app) fn remove(&self, directory: &Path) -> io::Result<()> {
        match fs::remove_file(self.path(directory)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn path(&self, directory: &Path) -> PathBuf {
        directory.join(format!("{}-{}.tgz", self.id, self.version))
    }

    fn url(&self) -> String {
        let name = self.npm.rsplit('/').next().unwrap_or(self.npm);
        format!(
            "https://registry.npmjs.org/{}/-/{}-{}.tgz",
            self.npm, name, self.version
        )
    }

    async fn download(&self) -> io::Result<Vec<u8>> {
        let client = Client::new(Options {
            https_only: true,
            use_env_proxy: true,
            follow_redirects: true,
            timeout: Some(Duration::from_secs(60)),
            ..Options::default()
        })?;
        let mut response = client
            .get(self.url())
            .send()
            .await
            .and_then(http::Response::error_for_status)?;
        let mut archive = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if archive.len() + chunk.len() > MAX_ARCHIVE {
                return Err(invalid("Language package exceeds the download size limit"));
            }
            archive.extend_from_slice(&chunk);
        }
        Ok(archive)
    }

    fn install_archive(&self, directory: &Path, archive: &[u8]) -> io::Result<()> {
        self.verify(archive)?;
        let config = self.compile(archive)?;
        let mut parser = Parser::new();
        parser.set_wasm_store(store()?).map_err(io::Error::other)?;
        parser
            .set_language(&config.language)
            .map_err(io::Error::other)?;
        parser
            .parse("", None)
            .ok_or_else(|| invalid("The installed grammar could not parse a document"))?;

        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(archive)?;
        file.as_file().sync_all()?;
        file.persist(self.path(directory))
            .map_err(|error| error.error)?;
        let _ = self.compiled.set(config);
        Ok(())
    }

    pub(super) fn configuration(
        &'static self,
        directory: &Path,
    ) -> io::Result<&'static HighlightConfiguration> {
        let path = self.path(directory);
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Language package is not installed",
            ));
        }
        if let Some(config) = self.compiled.get() {
            return Ok(config);
        }
        let archive = read_bounded(fs::File::open(path)?, MAX_ARCHIVE)?;
        self.verify(&archive)?;
        let config = self.compile(&archive)?;
        Ok(self.compiled.get_or_init(move || config))
    }

    fn verify(&self, archive: &[u8]) -> io::Result<()> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut digest = String::with_capacity(64);
        for byte in Sha256::digest(archive) {
            digest.push(HEX[(byte >> 4) as usize] as char);
            digest.push(HEX[(byte & 0x0f) as usize] as char);
        }
        if digest == self.sha256 {
            Ok(())
        } else {
            Err(invalid(
                "Language package checksum does not match the published version",
            ))
        }
    }

    fn compile(&self, bytes: &[u8]) -> io::Result<HighlightConfiguration> {
        let grammar_path = format!("package/tree-sitter-{}.wasm", self.id);
        let mut archive = tar::Archive::new(GzDecoder::new(bytes));
        let mut grammar = None;
        let mut highlights = None;
        let mut injections = String::new();
        let mut locals = String::new();
        for entry in archive.entries()? {
            let entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?;
            match path.to_str() {
                Some(path) if path == grammar_path => {
                    grammar = Some(read_bounded(entry, MAX_GRAMMAR)?)
                }
                Some("package/queries/highlights.scm") => highlights = Some(read_query(entry)?),
                Some("package/queries/injections.scm") => injections = read_query(entry)?,
                Some("package/queries/locals.scm") => locals = read_query(entry)?,
                _ => {}
            }
        }
        let grammar =
            grammar.ok_or_else(|| invalid("Language package is missing its WASM parser"))?;
        let highlights =
            highlights.ok_or_else(|| invalid("Language package is missing highlights.scm"))?;
        let language = store()?
            .load_language(self.id, &grammar)
            .map_err(|error| invalid(format!("{error}: {}", error.message)))?;
        configuration(language, self.id, &highlights, &injections, &locals)
            .map_err(io::Error::other)
    }
}

pub(in crate::app) static PACKAGES: [Package; 7] = [
    Package::new(
        "c_sharp",
        "C#",
        &["cs", "csx"],
        "0.24.0",
        "tree-sitter-c-sharp",
        "8077a5ccc21f071ee92444dce678bd9a1f2908e5d4c4bd3d63f395c5316f81fe",
    ),
    Package::new(
        "go",
        "Go",
        &["go"],
        "0.25.0",
        "tree-sitter-go",
        "f7265544d6b297797dc3675c02b76fb182c177ce29fda10ac1f36e9ab33fd90e",
    ),
    Package::new(
        "java",
        "Java",
        &["java"],
        "0.23.5",
        "tree-sitter-java",
        "6b6c1b62605f9d8bb80efd2ebe5951a87b182faafa3eeb67c460a667818551b6",
    ),
    Package::new(
        "lua",
        "Lua",
        &["lua"],
        "0.4.1",
        "@tree-sitter-grammars/tree-sitter-lua",
        "5029b9b0bfa1d73db8ae288347da5e012316ecc544c1b8f06349c9c1dd247c89",
    ),
    Package::new(
        "php",
        "PHP",
        &["php", "phtml"],
        "0.24.2",
        "tree-sitter-php",
        "fdd22530d3845540ba74a1199d3f67204a608c99994bb423645d3f0cfdaead94",
    ),
    Package::new(
        "ruby",
        "Ruby",
        &["rb", "rake", "gemspec"],
        "0.23.1",
        "tree-sitter-ruby",
        "1f0f0c100e31ddf650962ebb1f1fb8420bdbabccd49582f6e731ea7478db639d",
    ),
    Package::new(
        "zig",
        "Zig",
        &["zig", "zon"],
        "1.1.2",
        "@tree-sitter-grammars/tree-sitter-zig",
        "2512a88611e400dbafb9cb79b247c7f2671ed034e1714b33df29712ee93e534c",
    ),
];

pub(in crate::app) fn package_for_path(path: &Path) -> Option<&'static Package> {
    let extension = path.extension()?.to_str()?;
    PACKAGES.iter().find(|package| {
        package
            .extensions
            .iter()
            .any(|item| item.eq_ignore_ascii_case(extension))
    })
}

pub(super) fn store() -> io::Result<WasmStore> {
    static ENGINE: OnceLock<Result<wasmtime::Engine, String>> = OnceLock::new();
    let engine = ENGINE
        .get_or_init(|| {
            wasmtime::Engine::new(&wasmtime::Config::new()).map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| io::Error::other(error.clone()))?;
    WasmStore::new(engine).map_err(io::Error::other)
}

fn read_bounded(reader: impl Read, maximum: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(invalid("Language package file exceeds its size limit"));
    }
    Ok(bytes)
}

fn read_query(reader: impl Read) -> io::Result<String> {
    String::from_utf8(read_bounded(reader, MAX_QUERY)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
