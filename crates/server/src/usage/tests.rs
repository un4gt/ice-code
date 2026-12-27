use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    path::PathBuf,
    time::Duration,
};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use serde_json::{Value, json};

use super::{
    cache::Cache,
    sources::{Format, Source},
    *,
};

#[test]
fn discover_only_includes_used_providers_unless_expanded() -> io::Result<()> {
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
    assert!(scoped.sources.contains(&used_root));
    assert!(!scoped.sources.contains(&disabled_root));
    assert!(!scoped.sources.contains(&removed_root));
    assert!(
        !scoped
            .sources
            .iter()
            .any(|source| source.provider == Provider::Codex)
    );
    assert!(scoped.providers.contains(&Provider::Pi));
    assert!(!scoped.providers.contains(&Provider::Codex));
    assert!(!scoped.providers.contains(&Provider::OpenCode));

    let broad = super::sources::discover(directory.path(), &config, &used, true)?;
    assert!(broad.sources.contains(&used_root));
    assert!(
        !broad.sources.contains(&disabled_root),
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
            instance_settings: Some(ice::provider::instance::Settings {
                claude: ice::provider::claude::Settings {
                    home_path: claude_home.display().to_string(),
                    usage_access: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
        },
    )?;
    assert!(
        super::sources::discover(directory.path(), &config, &used, true)?
            .sources
            .contains(&disabled_root)
    );
    assert!(broad.sources.contains(&removed_root));
    Ok(())
}

#[test]
fn antigravity_transcript_usage_is_discovered_and_deduplicated_against_full_log() -> io::Result<()>
{
    use crate::provider::registry::{self, ProviderDriver};

    let directory = tempfile::tempdir()?;
    let config = ConfigFile::new(directory.path().join("config.toml"));
    registry::update_instance(
        &config,
        "antigravity-test",
        registry::InstanceEdit {
            driver: ProviderDriver::Antigravity,
            display_name: "Antigravity Test".into(),
            command: String::new(),
            enabled: true,
            create: true,
            custom_models: None,
            instance_settings: None,
        },
    )?;
    let logs = crate::provider::antigravity::profile_path(directory.path(), "antigravity-test")
        .join("antigravity-acp")
        .join("brain")
        .join("session-1")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&logs)?;
    let now = Utc::now();
    let entry = json!({
        "type": "PLANNER_RESPONSE",
        "source": "MODEL",
        "created_at": now,
        "model": "gemini-4-neon-xhigh",
        "input_tokens": 2246,
        "cache_read_tokens": 12017,
        "output_tokens": 150,
        "step_index": 3
    });
    fs::write(logs.join("transcript.jsonl"), format!("{entry}\n"))?;
    fs::write(logs.join("transcript_full.jsonl"), format!("{entry}\n"))?;

    let unused = super::sources::discover(directory.path(), &config, &BTreeSet::new(), false)?;
    assert!(unused.providers.is_empty());
    assert!(unused.sources.is_empty());
    let used = BTreeSet::from(["antigravity-test".to_owned()]);
    let discovered = super::sources::discover(directory.path(), &config, &used, false)?;
    assert!(discovered.providers.contains(&Provider::Antigravity));
    assert!(!discovered.providers.contains(&Provider::OpenCode));
    assert!(!discovered.providers.contains(&Provider::Pi));

    let mut index = Cache::open(directory.path())?;
    index.refresh(discovered.sources, now.timestamp_millis())?;
    let report = snapshot(&index);
    let ag = &report.records[&Provider::Antigravity];
    assert_eq!(ag.len(), 1);
    assert_eq!(ag[0].model, "gemini-4-neon-xhigh");
    assert_eq!(ag[0].rate_model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(ag[0].tokens, [2246, 12017, 0, 150]);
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
    index.select_sources(narrow.clone(), now.timestamp_millis())?;
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);
    index.refresh(narrow, now.timestamp_millis() + 1)?;
    assert_eq!(snapshot(&index).records[&Provider::Pi][0].tokens[0], 8);
    index.select_sources(broad, now.timestamp_millis() + 2)?;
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
    index.select_sources(source.clone(), now.timestamp_millis())?;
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
        compress_to_vec(contents.as_slice(), CompressionLevel::Fastest),
    )?;
    fs::remove_file(&path)?;
    index.refresh(source.clone(), now.timestamp_millis() + 6)?;
    assert!(snapshot(&index).warnings.is_empty());
    assert_eq!(snapshot(&index).records[&Provider::Pi].len(), 1);
    drop(index);
    let mut reopened = Cache::open(directory.path())?;
    reopened.select_sources(source, now.timestamp_millis() + 7)?;
    assert_eq!(snapshot(&reopened).records[&Provider::Pi].len(), 1);
    Ok(())
}

#[test]
fn archive_joins_split_records_and_rejects_a_corrupt_final_frame() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.jsonl.zst");
    let now = Utc::now();
    let line = format!("{}\n", pi_message("archived", now, 19));
    let (start, end) = line.as_bytes().split_at(line.len() / 2);
    let mut archive = compress_to_vec(start, CompressionLevel::Fastest);
    // Zstandard skippable frame containing three bytes of metadata.
    archive.extend_from_slice(b"\x50\x2a\x4d\x18\x03\x00\x00\x00abc");
    archive.extend(compress_to_vec(end, CompressionLevel::Fastest));
    fs::write(&path, &archive)?;

    let source = sources(directory.path().to_owned(), Provider::Pi, Format::Jsonl);
    let mut index = Cache::open(directory.path())?;
    index.refresh(source.clone(), now.timestamp_millis())?;
    let valid = snapshot(&index);
    assert!(valid.warnings.is_empty());
    assert_eq!(valid.records[&Provider::Pi].len(), 1);
    assert_eq!(valid.records[&Provider::Pi][0].tokens[0], 19);

    // A bad checksum must not replace the last good index with partial data.
    archive.extend(compress_to_vec(line.as_bytes(), CompressionLevel::Fastest));
    let checksum = archive
        .last_mut()
        .ok_or_else(|| io::Error::other("empty archive"))?;
    *checksum ^= 1;
    fs::write(&path, archive)?;
    index.refresh(source, now.timestamp_millis() + 1)?;
    let partial = snapshot(&index);
    assert!(partial.sources[0].partial);
    assert_eq!(partial.sources[0].skipped_files, 1);
    assert_eq!(partial.records[&Provider::Pi][0].tokens[0], 19);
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

#[test]
fn refresh_records_per_source_file_and_malformed_diagnostics() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let root_a = directory.path().join("pi-a");
    let root_b = directory.path().join("pi-b");
    fs::create_dir_all(&root_a)?;
    fs::create_dir_all(&root_b)?;

    let now = Utc::now();
    // Two valid files in root_a (one with 0 usage records, one with 1 valid + 2 malformed lines).
    fs::write(root_a.join("empty.jsonl"), "{\"type\":\"session\"}\n")?;
    fs::write(
        root_a.join("active.jsonl"),
        format!(
            "{}\nnot-json-line\n{{\"type\":\"message\",\"usage\":broken}}\n",
            pi_message("m1", now, 12)
        ),
    )?;
    // One valid file in root_b.
    fs::write(
        root_b.join("other.jsonl"),
        format!("{}\n", pi_message("m2", now, 7)),
    )?;

    let all_sources = BTreeSet::from([
        Source {
            provider: Provider::Pi,
            root: root_a.clone(),
            format: Format::Jsonl,
        },
        Source {
            provider: Provider::Pi,
            root: root_b.clone(),
            format: Format::Jsonl,
        },
    ]);
    let mut index = Cache::open(directory.path())?;
    index.refresh(all_sources, now.timestamp_millis() + 1)?;
    let snap = snapshot(&index);
    assert_eq!(snap.sources.len(), 2);

    let src_a = snap
        .sources
        .iter()
        .find(|s| s.root == root_a)
        .ok_or_else(|| io::Error::other("missing source A"))?;
    assert!(src_a.exists);
    assert_eq!(src_a.scanned_files, 2);
    assert_eq!(src_a.skipped_files, 0);
    assert_eq!(src_a.malformed_records, 2);
    assert_eq!(src_a.records.len(), 1);

    let src_b = snap
        .sources
        .iter()
        .find(|s| s.root == root_b)
        .ok_or_else(|| io::Error::other("missing source B"))?;
    assert!(src_b.exists);
    assert_eq!(src_b.scanned_files, 1);
    assert_eq!(src_b.malformed_records, 0);
    assert_eq!(src_b.records.len(), 1);
    Ok(())
}

#[test]
fn single_root_source_snapshot_shares_provider_records_arc() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("pi-only");
    fs::create_dir_all(&root)?;
    let now = Utc::now();
    fs::write(
        root.join("session.jsonl"),
        format!("{}\n", pi_message("m1", now, 12)),
    )?;
    let mut index = Cache::open(directory.path())?;
    index.refresh(
        sources(root, Provider::Pi, Format::Jsonl),
        now.timestamp_millis() + 1,
    )?;
    let snap = snapshot(&index);
    assert_eq!(snap.sources.len(), 1);
    let provider_records = snap
        .records
        .get(&Provider::Pi)
        .ok_or_else(|| io::Error::other("missing Pi provider records"))?;
    assert!(Arc::ptr_eq(provider_records, &snap.sources[0].records));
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

#[test]
fn freehand_journals_share_the_incremental_index_and_deduplicate_forks() -> io::Result<()> {
    use crate::provider::registry::{ProviderDriver, ProviderInstanceConfig};
    let directory = tempfile::tempdir()?;
    let config = ConfigFile::new(directory.path().join("config.toml"));
    let home = directory.path().join("freehand-data");
    let mut instance = ProviderInstanceConfig::builtin(ProviderDriver::Acp);
    instance.enabled = Some(true);
    instance.set_command("/bin/freehand".into());
    instance
        .options
        .insert("env".into(), json!({"FREEHAND_HOME": home}));
    config.update_section("providers", BTreeMap::new(), |providers| {
        providers.insert("custom-name".to_owned(), instance);
        Ok(())
    })?;
    let used = BTreeSet::from(["custom-name".to_owned()]);
    let discovered = sources::discover(directory.path(), &config, &used, false)?;
    assert!(discovered.acp.is_empty());
    assert_eq!(discovered.providers, BTreeSet::from([Provider::FreeHand]));
    let now = Utc::now().timestamp_millis();
    let mut call = json!({
        "kind":"model_call", "ts": now as f64 / 1000.0, "turn":1, "request":1,
        "model":"alias", "request_model":"charged", "input_tokens":100, "cached_tokens":70,
        "cache_write_tokens":10, "output_tokens":25, "reasoning_tokens":12, "cost_usd":0.025
    });
    let logs = home.join("sessions/a/log");
    let fork = home.join("sessions/b/log");
    fs::create_dir_all(&logs)?;
    fs::create_dir_all(&fork)?;
    let journal = logs.join("journal.jsonl");
    fs::write(&journal, format!("{call}\n"))?;
    fs::copy(&journal, fork.join("journal.jsonl"))?;
    call["request"] = json!(2);
    fs::write(logs.join("trace.jsonl"), format!("{call}\n"))?;
    let mut index = Cache::open(directory.path())?;
    index.refresh(discovered.sources.clone(), now)?;
    let first = snapshot(&index);
    let entries = &first.records[&Provider::FreeHand];
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tokens, [20, 70, 10, 25]);
    assert_eq!(entries[0].reasoning, 12);
    assert_eq!(entries[0].reported_cost, Some(0.025));
    drop(index);
    let keepalive = json!({"kind":"cache_keepalive","ok":true,"ts":now as f64 / 1000.0,
        "input_tokens":12,"cached_tokens":12,"output_tokens":0});
    writeln!(
        OpenOptions::new().append(true).open(&journal)?,
        "{keepalive}"
    )?;
    let mut reopened = Cache::open(directory.path())?;
    reopened.select_sources(discovered.sources.clone(), now)?;
    assert_eq!(snapshot(&reopened).records[&Provider::FreeHand].len(), 1);
    reopened.refresh(discovered.sources, now)?;
    let second = snapshot(&reopened);
    let entries = &second.records[&Provider::FreeHand];
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].tokens, [0, 12, 0, 0]);
    assert_eq!(entries[1].model, "charged");
    Ok(())
}

#[test]
fn acp_workspace_counts_only_local_runs_and_keeps_instances_and_scopes_separate() -> io::Result<()>
{
    use crate::provider::registry::{ProviderDriver, ProviderInstanceConfig};
    use ice::orchestration::{ModelSelection, Run, Workspace};
    use ice_provider_acp::usage::prompt_usage;

    let directory = tempfile::tempdir()?;
    let home = directory.path();
    let config = ConfigFile::new(home.join("config.toml"));
    config.update_section("providers", BTreeMap::new(), |providers| {
        let mut instance = ProviderInstanceConfig::builtin(ProviderDriver::Acp);
        instance.enabled = Some(true);
        instance.set_command("generic".into());
        providers.insert("cumulative".to_owned(), instance.clone());
        instance
            .options
            .insert("usage_scope".into(), json!("prompt"));
        providers.insert("individual".to_owned(), instance);
        Ok(())
    })?;
    let env = EnvironmentIdentity {
        id: uuid::Uuid::nil(),
        name: "Test".into(),
    };
    let mut ws = Workspace::default();
    ws.add_project("p".into(), home.into(), "Test".into(), None)?;
    let sample = |id: &str, input: u64| {
        let model = ModelSelection {
            instance_id: id.into(),
            model: "test".into(),
        };
        let mut run = Run::new(
            model,
            Default::default(),
            "msg".into(),
            "hello".into(),
            vec![],
        );
        run.provider_thread_id = Some("same-id".into());
        run.token_usage = prompt_usage(&json!({"inputTokens":input, "outputTokens":4,
            "cachedReadTokens":3, "cachedWriteTokens":2, "thoughtTokens":1}));
        run
    };
    assert!(prompt_usage(&json!({"used":99,"size":100})).is_none());
    let inherited = sample("cumulative", 500);
    ws.open_thread(
        "a".into(),
        "p".into(),
        "Test".into(),
        inherited.model.clone(),
    )?;
    let thread = ws.thread_mut("a")?;
    thread.metadata.inherited_runs = 1;
    // Run::new timestamps each turn. Construct them in the same order as the history.
    let first_local = sample("cumulative", 10);
    let mut without_details = sample("cumulative", 15);
    without_details.token_usage = prompt_usage(&json!({"inputTokens":15, "outputTokens":4}));
    thread.runs = vec![
        inherited,
        first_local,
        without_details,
        sample("cumulative", 15),
        sample("individual", 10),
        sample("individual", 15),
    ];
    let service = Service::default();
    let read = |ws: &Workspace| service.snapshot(home, &config, &env, &ws.threads, false, true);
    let first = read(&ws)?;
    let records = &first.records[&Provider::Acp];
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].tokens, [5, 3, 2, 4]);
    assert_eq!(records[1].tokens, [5, 0, 0, 0]);
    assert_eq!(records[3].tokens, [10, 3, 2, 4]);
    assert_ne!(records[0].session, records[2].session);
    assert!(Arc::ptr_eq(records, &read(&ws)?.records[&Provider::Acp]));
    ws.thread_mut("a")?.runs.push(sample("cumulative", 7));
    let changed = read(&ws)?;
    assert_eq!(changed.sources.len(), 1);
    assert_eq!(changed.sources[0].records.len(), 5);
    assert_eq!(changed.sources[0].records[4].tokens, [2, 3, 2, 4]);
    ws.threads.clear();
    assert!(!read(&ws)?.records.contains_key(&Provider::Acp));
    Ok(())
}
