use super::write_atomic;
use ice::http::{Client, Options, Response};
use ice::usage::PriceTable;
use serde_json::Value;
use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

const RATES_FILE: &str = "usage-model-prices.json";
const RATES_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const RATES_TTL: Duration = Duration::from_secs(86_400);
const MAX_RATES_FILE: usize = 16 * 1024 * 1024;

fn parse(bytes: &[u8]) -> io::Result<PriceTable> {
    let value = serde_json::from_slice::<Value>(bytes)?;
    let table = PriceTable::read(&value);
    if table.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No valid model rates",
        ));
    }
    Ok(table)
}

pub(super) fn load(userdata: &Path) -> io::Result<PriceTable> {
    let path = userdata.join(RATES_FILE);
    if fs::metadata(&path)?.len() > MAX_RATES_FILE as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Model rate file is too large",
        ));
    }
    parse(&fs::read(path)?)
}

pub(super) fn modified(userdata: &Path) -> Option<SystemTime> {
    fs::metadata(userdata.join(RATES_FILE))
        .and_then(|metadata| metadata.modified())
        .ok()
}

pub(super) fn fresh(modified: Option<SystemTime>) -> bool {
    modified
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age < RATES_TTL)
}

pub(super) async fn refresh(userdata: &Path) -> io::Result<PriceTable> {
    let path = userdata.join(RATES_FILE);
    if fresh(modified(userdata))
        && let Ok(table) = load(userdata)
    {
        return Ok(table);
    }
    match download().await {
        Ok((bytes, table)) => {
            write_atomic(&path, &bytes)?;
            Ok(table)
        }
        Err(error) => load(userdata).or(Err(error)),
    }
}

async fn download() -> io::Result<(Vec<u8>, PriceTable)> {
    let client = Client::new(Options {
        use_env_proxy: true,
        follow_redirects: true,
        timeout: Some(Duration::from_secs(8)),
        ..Options::default()
    })?;
    let mut response = client
        .get(RATES_URL)
        .send()
        .await
        .and_then(Response::error_for_status)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > MAX_RATES_FILE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Model rate file is too large",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let table = parse(&bytes)?;
    Ok((bytes, table))
}
