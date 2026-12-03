use super::*;
use std::collections::BTreeMap;

pub(super) fn entries(db: &Connection, prefix: &str) -> Result<BTreeMap<String, Value>> {
    let mut statement = db
        .prepare("SELECT key,value FROM kv WHERE substr(key,1,length(?1))=?1 ORDER BY key")
        .map_err(io::Error::other)?;
    let rows = statement
        .query_map([prefix], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(io::Error::other)?;
    rows.map(|row| {
        let (key, encoded) = row.map_err(io::Error::other)?;
        Ok((key, serde_json::from_str(&encoded)?))
    })
    .collect()
}

pub(super) fn set(db: &Connection, key: &str, value: Option<&Value>) -> Result<()> {
    if let Some(value) = value {
        db.execute(
            "INSERT OR REPLACE INTO kv VALUES(?1,?2)",
            params![key, value.to_string()],
        )
        .map_err(io::Error::other)?;
    } else {
        db.execute("DELETE FROM kv WHERE key=?1", [key])
            .map_err(io::Error::other)?;
    }
    Ok(())
}

pub(super) fn action(db: &Connection, action: &str, args: &Value) -> Result<Value> {
    let prefix = match action {
        "store" => args["key"].as_str().unwrap_or(""),
        "store_set" | "store_delete" => {
            let key = field(args, "key")?;
            let value = if action == "store_set" {
                Some(args.get("value").ok_or_else(|| invalid("Missing value"))?)
            } else {
                None
            };
            set(db, key, value)?;
            key
        }
        _ => return Err(invalid("Unknown store action")),
    };
    let entries = entries(db, prefix)?
        .into_iter()
        .map(|(key, value)| json!({"key":key,"value":value}))
        .collect::<Vec<_>>();
    Ok(json!({"entries":entries}))
}
