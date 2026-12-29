use ice_code_mcp::{Error, Result};
use ice_workspace::pull_request::github::Github;
use serde_json::{Value, json};

pub fn client() -> Result<Github> {
    Github::new().map_err(host_error)
}

pub async fn request(
    client: &Github,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<(Value, bool)> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(Error::invalid("Invalid GitHub API route."));
    }
    client.api(method, path, body).await.map_err(host_error)
}

fn host_error(error: ice_workspace::pull_request::Error) -> Error {
    Error::code("orchestration_error", error.to_string())
}

pub fn query(route: &str, params: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(params);
    format!("{route}?{}", query.finish())
}

pub fn strings(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value[key].as_str().map(str::to_owned))
        .collect()
}

pub fn page(cursor: Option<&str>) -> Result<u64> {
    cursor
        .map(|cursor| {
            cursor
                .parse::<u64>()
                .ok()
                .filter(|page| *page > 0)
                .ok_or_else(|| Error::invalid("Invalid page cursor."))
        })
        .transpose()
        .map(|page| page.unwrap_or(1))
}

pub(crate) fn body(value: &Value, name: &str, max: usize) -> Result<String> {
    let value = value
        .as_str()
        .ok_or_else(|| Error::invalid(format!("{name} is required")))?;
    Ok(crate::text(value, name, max)?.to_owned())
}

pub fn object_with(base: Value, extra: Value) -> Value {
    let mut object = base.as_object().cloned().unwrap_or_default();
    object.extend(extra.as_object().cloned().unwrap_or_default());
    json!(object)
}
