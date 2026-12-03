use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    path::PathBuf,
    time::Duration,
};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use super::{
    cache::Cache,
    sources::{Format, Source},
    *,
};

#[test]
fn discover_uses_configured_or_used_providers_by_default() -> io::Result<()> {
    use crate::provider::{
        pi,
        registry::{self, ProviderDriver, ProviderInstanceConfig},
    };

    let directory = tempfile::tempdir()?;
    let config = ConfigFile::new(directory.path().join("config.toml"));
    let claude_home = directory.path().join("old-claude");
    let projects = claude_home.join("projects");
    let removed_pi = directory
        .path()
        .join("providers")
        .join("pi")
        .join(uuid::Uuid::nil().to_string());
    fs::create_dir_all(&projects)?;
    fs::create_dir_all(&removed_pi)?;
    let pi = pi::session_directory(directory.path(), "pi");
    fs::create_dir_all(&pi)?;
    registry::update_instance(
        &config,
        "claude",
        registry::InstanceEdit {
            driver: ProviderDriver::Claude,
            display_name: "Claude".into(),
            command: String::new(),
            enabled: true,
            create: false,
            custom_models: None,
            instance_settings: None,
        },
    )?;
    assert_eq!(registry::configured_instances(&config)?.len(), 1);
    let mut disabled = ProviderInstanceConfig::builtin(ProviderDriver::Claude);
    disabled.enabled = Some(false);
    disabled
        .options
        .insert("home_path".into(), json!(claude_home));
    config.update_section("providers", BTreeMap::new(), |providers| {
        providers.insert("old-claude".to_owned(), disabled);
        Ok(())
    })?;

    let disabled_root = Source {
        provider: Provider::Claude,
        root: fs::canonicalize(projects)?,
        format: Format::Jsonl,
    };
    let used_root = Source {
        provider: Provider::Pi,
        root: fs::canonicalize(pi)?,
        format: Format::Jsonl,
    };
    let removed_root = Source {
        root: fs::canonicalize(removed_pi)?,
        ..used_root.clone()
    };
    let used = BTreeSet::from(["pi".to_owned()]);
    let scoped = super::sources::discover(directory.path(), &config, &used, false)?;
    assert!(scoped.contains(&used_root));
    assert!(!scoped.contains(&disabled_root));
    assert!(!scoped.contains(&removed_root));
    assert!(
        !scoped
            .iter()
            .any(|source| source.provider == Provider::Codex)
    );

    let broad = super::sources::discover(directory.path(), &config, &used, true)?;
    assert!(broad.contains(&used_root));
    assert!(
        !broad.contains(&disabled_root),
        "a broad scan still requires Claude instance consent"
    );
    registry::update_instance(
        &config,
        "old-claude",
        registry::InstanceEdit {
            driver: ProviderDriver::Claude,
            display_name: "Old Claude".into(),
            command: String::new(),
            enabled: false,
            create: false,
            custom_models: None,
            instance_settings: Some(t3coder_core::provider::instance::Settings {
                claude: t3coder_core::provider::claude::Settings {
                    home_path: claude_home.display().to_string(),
                    usage_access: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
        },
    )?;
    assert!(
        super::sources::discover(directory.path(), &config, &used, true)?.contains(&disabled_root)
    );
    assert!(broad.contains(&removed_root));
    Ok(())
}

#[test]
fn cached_records_respect_the_current_source_scope_before_refresh() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let now = Utc::now();
    let selected = directory.path().join("selected");
    fs::create_dir(&selected)?;
    fs::write(
        selected.join("present.jsonl"),
        format!("{}\n", pi_message("one", now, 8)),
    )?;
    fs::write(
        directory.path().join("other.jsonl"),
        format!("{}\n", pi_message("two", now, 12)),
    )?;
    let broad = sources(directory.path().to_owned(), Provider::Pi, Format::Jsonl);
    let narrow = sources(selected, Provider::Pi, Format::Jsonl);
    let mut index = Cache::open(directory.path())?;
    index.refresh(broad.clone(), now.timestamp_millis())?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 2);
    drop(index);

    let mut index = Cache::open(directory.path())?;
    index.select_sources(narrow.clone(), now.timestamp_millis());
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);
    index.refresh(narrow, now.timestamp_millis() + 1)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi][0].tokens[0], 8);
    index.select_sources(broad, now.timestamp_millis() + 2);
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 2);
    Ok(())
}

#[test]
fn transcript_index_resumes_after_restart_and_replaces_rewritten_records() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.jsonl");
    let now = Utc::now();
    let first = pi_message("first", now, 9);
    let second = pi_message("second", now, 7).to_string();
    let mut writer = File::create(&path)?;
    writeln!(
        writer,
        "{}",
        json!({"type":"session", "id":"native-session"})
    )?;
    writeln!(writer, "{first}")?;
    writer.write_all(&second.as_bytes()[..second.len() - 1])?;
    drop(writer);

    let source = sources(directory.path().to_owned(), Provider::Pi, Format::Jsonl);
    let mut index = Cache::open(directory.path())?;
    index.refresh(source.clone(), now.timestamp_millis())?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);
    drop(index);

    let mut index = Cache::open(directory.path())?;
    index.select_sources(source.clone(), now.timestamp_millis());
    let cached = snapshot(&index);
    assert_eq!(cached.records[&Provider::Pi][0].tokens, [9, 3, 0, 2]);
    index.refresh(source.clone(), now.timestamp_millis() + 1)?;
    assert!(Arc::ptr_eq(
        &cached.records[&Provider::Pi],
        &snapshot(&index).records[&Provider::Pi]
    ));

    OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(b"}")?;
    index.refresh(source.clone(), now.timestamp_millis() + 2)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 2);
    OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(b"\n")?;
    index.refresh(source.clone(), now.timestamp_millis() + 3)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 2);

    let contents = fs::read_to_string(&path)?;
    let rewritten = contents.replace("\"input\":7", "\"input\":4");
    assert_eq!(rewritten.len(), contents.len());
    fs::write(&path, rewritten)?;
    File::options()
        .write(true)
        .open(&path)?
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(1))?;
    index.refresh(source.clone(), now.timestamp_millis() + 4)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi][1].tokens[0], 4);

    fs::write(&path, format!("{first}\n"))?;
    index.refresh(source.clone(), now.timestamp_millis() + 5)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);

    let contents = fs::read(&path)?;
    fs::write(
        path.with_extension("jsonl.zst"),
        zstd::stream::encode_all(contents.as_slice(), 1)?,
    )?;
    fs::remove_file(&path)?;
    index.refresh(source.clone(), now.timestamp_millis() + 6)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);
    drop(index);
    let mut reopened = Cache::open(directory.path())?;
    reopened.select_sources(source, now.timestamp_millis() + 7);
    assert_eq!(snapshot(&reopened).records[&Provider::Pi].len(), 1);
    Ok(())
}

#[test]
fn historical_copies_merge_without_losing_equal_codex_requests() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let claude = directory.path().join("claude");
    let codex = directory.path().join("codex");
    fs::create_dir(&claude)?;
    fs::create_dir(&codex)?;
    let now = Utc::now();
    let event = |total| {
        json!({
            "type": "event_msg", "timestamp": now,
            "payload": {"type":"token_count", "info": {
                "last_token_usage": {"input_tokens": 10, "output_tokens": 2,
                    "cached_input_tokens": 3, "reasoning_output_tokens": 1},
                "total_token_usage": {"input_tokens": total * 10, "output_tokens": total * 2,
                    "cached_input_tokens": total * 3, "reasoning_output_tokens": total}
            }}
        })
    };
    let meta = json!({"type":"session_meta", "payload":{"id":"session"}});
    let turn = json!({"type":"turn_context", "payload":{"model":"gpt-5.4"}});
    let first = event(1);
    let second = event(2);
    fs::write(
        codex.join("original.jsonl"),
        format!("{meta}\n{turn}\n{first}\n{second}\n"),
    )?;
    fs::write(
        codex.join("copy.jsonl"),
        format!("{meta}\n{turn}\n{first}\n"),
    )?;

    let assistant = |input, output, cost| {
        json!({
            "type":"assistant", "timestamp":now, "sessionId":"session", "requestId":"request",
            "costUSD":cost, "message":{"id":"message", "model":"claude-opus-4-6",
                "usage":{"input_tokens":input, "output_tokens":output}}
        })
    };
    fs::write(
        claude.join("first.jsonl"),
        format!("{}\n", assistant(12, 2, 0.01)),
    )?;
    fs::write(
        claude.join("second.jsonl"),
        format!("{}\n", assistant(8, 9, 0.02)),
    )?;
    let mut index = Cache::open(directory.path())?;
    let mut source = sources(codex, Provider::Codex, Format::Jsonl);
    source.extend(sources(claude, Provider::Claude, Format::Jsonl));
    index.refresh(source, now.timestamp_millis())?;
    let report = snapshot(&index);
    assert_eq!(report.records[&Provider::Codex].len(), 2);
    assert_eq!(report.records[&Provider::Codex][0].tokens, [7, 3, 0, 2]);
    assert_eq!(report.records[&Provider::Codex][0].reasoning, 1);
    assert_eq!(report.records[&Provider::Claude].len(), 1);
    let merged = &report.records[&Provider::Claude][0];
    assert_eq!(merged.tokens, [12, 0, 0, 9]);
    assert_eq!(merged.reported_cost, Some(0.02));
    Ok(())
}

#[test]
fn opencode_refresh_detects_wal_and_deduplicates_forked_messages()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let now = Utc::now().timestamp_millis();
    let database = Connection::open(directory.path().join("opencode.db"))?;
    database.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE session_message (id TEXT, session_id TEXT, time_created INTEGER,
             time_updated INTEGER, seq INTEGER, type TEXT, data TEXT);
         CREATE TABLE session_v2 (id TEXT, fork_session_id TEXT, time_created INTEGER, fork_boundary TEXT);",
    )?;
    let message = |output| {
        json!({"model":{"providerID":"opencode-go", "id":"model"},
        "tokens":{"input":8, "output":output, "reasoning":2, "cache":{"read":3}}, "cost":0.25})
        .to_string()
    };
    let original = message(4);
    let insert = "INSERT INTO session_message VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)";
    database.execute(
        insert,
        params!["original", "parent", now, 1, "assistant", original],
    )?;
    database.execute(
        insert,
        params!["copy", "fork", now, 1, "assistant", original],
    )?;
    database.execute(
        "INSERT INTO session_v2 VALUES ('fork', 'parent', ?1, ?2)",
        params![now + 1, r#"{"type":"through","messageID":"original"}"#],
    )?;

    let source = sources(
        directory.path().to_owned(),
        Provider::OpenCode,
        Format::Database,
    );
    let mut index = Cache::open(directory.path())?;
    index.refresh(source.clone(), now + 1)?;
    let first = snapshot(&index);
    assert_eq!(first.records[&Provider::OpenCode].len(), 1);
    assert_eq!(first.records[&Provider::OpenCode][0].tokens, [8, 3, 0, 6]);

    database.execute(
        "UPDATE session_message SET data = ?1, time_updated = ?2 WHERE id = 'original'",
        params![message(7), now + 2],
    )?;
    database.execute(
        insert,
        params!["next", "fork", now + 3, 2, "compaction", message(3)],
    )?;
    index.refresh(source, now + 4)?;
    let next = snapshot(&index);
    assert_eq!(next.records[&Provider::OpenCode].len(), 2);
    assert_eq!(next.records[&Provider::OpenCode][0].tokens, [8, 3, 0, 9]);
    assert_eq!(
        next.records[&Provider::OpenCode][1].reported_cost,
        Some(0.25)
    );
    Ok(())
}

fn snapshot(index: &Cache) -> Snapshot {
    index.snapshot(EnvironmentIdentity {
        id: uuid::Uuid::nil(),
        name: "test".into(),
    })
}

fn sources(root: PathBuf, provider: Provider, format: Format) -> BTreeSet<Source> {
    BTreeSet::from([Source {
        root,
        provider,
        format,
    }])
}

fn pi_message(id: &str, timestamp: DateTime<Utc>, input: u64) -> Value {
    json!({"type":"message", "id":id, "timestamp":timestamp,
        "message":{"role":"assistant", "provider":"anthropic", "model":"alias", "responseModel":"actual",
            "usage":{"input":input, "cacheRead":3, "output":2, "cost":{"total":0.05}}}})
}
