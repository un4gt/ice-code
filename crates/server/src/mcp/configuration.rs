use super::tools::{Context, Error, Result};
use crate::orchestration::{Orchestration, SecretStore};
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};
use uuid::Uuid;

type Servers = BTreeMap<String, Value>;
fn db(service: &Orchestration) -> io::Result<Connection> {
    let store = SecretStore::open(service.userdata())?;
    let db = Connection::open(store.mcp_database()).map_err(io::Error::other)?;
    db.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(io::Error::other)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS servers(scope TEXT NOT NULL, name TEXT NOT NULL, config TEXT NOT NULL, PRIMARY KEY(scope,name))").map_err(io::Error::other)?;
    Ok(db)
}
fn entries(db: &Connection, scope: &str) -> io::Result<Servers> {
    let mut stmt = db
        .prepare("SELECT name,config FROM servers WHERE scope=?1 ORDER BY name")
        .map_err(io::Error::other)?;
    let rows = stmt
        .query_map([scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(io::Error::other)?;
    rows.map(|r| {
        let (k, v) = r.map_err(io::Error::other)?;
        Ok((k, serde_json::from_str(&v)?))
    })
    .collect()
}
fn values(
    server: &mut Value,
    mut apply: impl FnMut(&str, &str, &mut Value) -> Result<()>,
) -> Result<()> {
    for field in ["env", "headers"] {
        if let Some(map) = server.get_mut(field).and_then(Value::as_object_mut) {
            for (k, v) in map {
                apply(field, k, v)?;
            }
        }
    }
    if let Some(v) = server
        .get_mut("oauth")
        .and_then(|o| o.get_mut("clientSecret"))
    {
        apply("oauth", "clientSecret", v)?;
    }
    Ok(())
}
fn project(mut configs: Servers, reveal: bool) -> Result<Servers> {
    for server in configs.values_mut() {
        values(server, |_, _, v| {
            if let Some(text) = v["privateValue"].as_str() {
                *v = if reveal {
                    json!(text)
                } else {
                    json!({"stored":!text.is_empty()})
                };
            }
            Ok(())
        })?;
    }
    Ok(configs)
}
pub(crate) fn effective(service: &Orchestration, project_id: &str) -> io::Result<Servers> {
    if !service
        .userdata()
        .join("secrets/mcp-servers.sqlite")
        .exists()
    {
        return Ok(Default::default());
    }
    let mut db = db(service)?;
    let tx = db.transaction().map_err(io::Error::other)?;
    let mut all = entries(&tx, "")?;
    for (name, entry) in entries(&tx, project_id)? {
        if entry.get("url").is_some() || entry.get("command").is_some() {
            all.insert(name, entry);
        } else if let Some(server) = all.get_mut(&name) {
            server["enabled"] = entry["enabled"].clone();
        }
    }
    all.retain(|_, v| v["enabled"] != false);
    project(all, true).map_err(|e| io::Error::other(e.into_message()))
}

// Rename one-use references before publishing the transaction. Drop restores
// every lease if a later reference or the database commit fails.
#[derive(Default)]
struct Leases {
    files: Vec<(PathBuf, PathBuf)>,
    committed: bool,
}
impl Drop for Leases {
    fn drop(&mut self) {
        for (original, lease) in &self.files {
            if self.committed {
                let _ = fs::remove_file(lease);
            } else {
                let _ = fs::rename(lease, original);
            }
        }
    }
}

pub(super) fn call(ctx: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let scope = args["projectId"].as_str().unwrap_or("");
    let mut db = db(ctx.service)?;
    let writing = name == "ice_mcp_server_update";
    if writing {
        ctx.can_write_environment()?;
    }
    let tx = db
        .transaction_with_behavior(if writing {
            rusqlite::TransactionBehavior::Immediate
        } else {
            rusqlite::TransactionBehavior::Deferred
        })
        .map_err(io::Error::other)?;
    let caller_project = ctx.service.read(|ws| {
        let caller = ctx.active_caller(ws)?;
        if !scope.is_empty() && !ws.projects.contains_key(scope) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Unknown project"));
        }
        Ok(caller.project_id.clone())
    })??;
    let mut leases = Leases::default();
    if writing {
        let key = args["name"].as_str().unwrap_or("");
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || matches!(key, "ice-code" | "ice-code-direct")
        {
            return Err(Error::invalid("Invalid or reserved MCP server name"));
        }
        if args["server"].is_null() {
            tx.execute(
                "DELETE FROM servers WHERE scope=?1 AND name=?2",
                [scope, key],
            )
            .map_err(io::Error::other)?;
        } else {
            let mut entry = args["server"].clone();
            let initial = entry
                .as_object()
                .ok_or_else(|| Error::invalid("Expected server settings"))?;
            if initial.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "command" | "url" | "enabled" | "env" | "args" | "oauth" | "headers"
                )
            }) {
                return Err(Error::invalid("Unknown server option"));
            }
            let stdio = entry["command"].is_string();
            let http = entry["url"].is_string();
            if stdio && http
                || stdio && (!entry["headers"].is_null() || !entry["oauth"].is_null())
                || http && (!entry["args"].is_null() || !entry["env"].is_null())
            {
                return Err(Error::invalid(
                    "Invalid combination of MCP transports and options",
                ));
            }
            if !stdio && !http {
                if scope.is_empty()
                    || initial.keys().any(|k| k != "enabled")
                    || !entries(&tx, "")?.contains_key(key)
                {
                    return Err(Error::invalid(
                        "An enabled override requires an environment server",
                    ));
                }
            } else if stdio {
                if entry["command"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(Error::invalid("Missing command"));
                }
                if entry["args"].is_null() {
                    entry["args"] = json!([])
                }
                if entry["env"].is_null() {
                    entry["env"] = json!({})
                }
            } else {
                let url = url::Url::parse(entry["url"].as_str().unwrap_or(""))
                    .map_err(|_| Error::invalid("Invalid server URL"))?;
                if !matches!(url.scheme(), "http" | "https") {
                    return Err(Error::invalid("An HTTP MCP server needs an HTTP(S) URL"));
                }
                if entry["headers"].is_null() {
                    entry["headers"] = json!({})
                }
            }
            entry["enabled"] = json!(entry["enabled"].as_bool().unwrap_or(true));
            let previous = entries(&tx, scope)?.remove(key).unwrap_or(Value::Null);
            let secrets = SecretStore::open(ctx.service.userdata())?;
            let mut paths = BTreeSet::new();
            values(&mut entry, |field, key, v| {
                if v.is_string() {
                    return Ok(());
                }
                if v["stored"] == true {
                    *v = previous[field][key]
                        .get("privateValue")
                        .filter(|p| p.as_str().is_some_and(|s| !s.is_empty()))
                        .map(|s| json!({"privateValue":s}))
                        .ok_or_else(|| Error::invalid("No secret stored at this key"))?;
                } else {
                    let reference = v["secretRef"]
                        .as_str()
                        .ok_or_else(|| Error::invalid("Missing secretRef"))?;
                    let (secret, path) = secrets.read_reference(reference, &caller_project)?;
                    if !paths.insert(path) {
                        return Err(Error::invalid("A secretRef can only be consumed once"));
                    }
                    let prefix = v["prefix"].as_str().unwrap_or("");
                    *v = json!({"privateValue":format!("{prefix}{secret}")});
                }
                Ok(())
            })?;
            for path in paths {
                let lease = path.with_file_name(format!("lease-{}", Uuid::new_v4()));
                fs::rename(&path, &lease)?;
                leases.files.push((path, lease));
            }
            tx.execute(
                "INSERT OR REPLACE INTO servers VALUES(?1,?2,?3)",
                params![scope, key, entry.to_string()],
            )
            .map_err(io::Error::other)?;
        }
    }
    let visible = project(entries(&tx, scope)?, false)?;
    tx.commit().map_err(io::Error::other)?;
    leases.committed = true;
    Ok(json!({"servers":visible}))
}
pub(crate) fn sdk_servers(servers: &Servers) -> Value {
    let mut mapped = Map::new();
    for (key, server) in servers {
        let mut value = server.clone();
        if let Some(obj) = value.as_object_mut() {
            obj.remove("enabled");
            obj.insert(
                "type".into(),
                json!(if server["url"].is_string() {
                    "http"
                } else {
                    "stdio"
                }),
            );
        }
        mapped.insert(key.clone(), value);
    }
    Value::Object(mapped)
}
pub(crate) fn codex_servers(servers: &Servers) -> Servers {
    servers
        .iter()
        .map(|(name, server)| {
            let mut config = server.clone();
            if let Some(obj) = config.as_object_mut() {
                obj.remove("enabled");
                if let Some(headers) = obj.remove("headers") {
                    obj.insert("http_headers".into(), headers);
                }
            }
            (format!("mcp_servers.{name}"), config)
        })
        .collect()
}
