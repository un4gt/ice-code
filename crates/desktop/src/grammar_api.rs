//! Version 1 of the ABI between Desktop and its bundled native language library.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum GrammarId {
    Shell = 0,
    C = 1,
    Cpp = 2,
    Css = 3,
    Html = 4,
    JavaScript = 5,
    Json = 6,
    Markdown = 7,
    Python = 8,
    Rust = 9,
    Toml = 10,
    TypeScript = 11,
    Tsx = 12,
    Yaml = 13,
    MarkdownInline = 14,
}

#[repr(C)]
pub struct GrammarAsset {
    pub language: unsafe extern "C" fn() -> *const (),
    pub highlights: QueryText,
    pub injections: QueryText,
    pub locals: QueryText,
}

#[repr(C)]
pub struct QueryText {
    data: *const u8,
    len: usize,
}

impl From<&'static str> for QueryText {
    fn from(value: &'static str) -> Self {
        Self {
            data: value.as_ptr(),
            len: value.len(),
        }
    }
}

impl QueryText {
    /// # Safety
    /// The bytes must come from the matching ABI in a library that stays loaded.
    #[allow(dead_code)]
    pub unsafe fn read(&self) -> Option<&str> {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(self.data, self.len) }).ok()
    }
}
