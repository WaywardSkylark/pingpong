// SPDX-License-Identifier: GPL-2.0-or-later
//! The audit log: every tool call an agent makes, written down in the settings folder's
//! `audit.log` (when, which agent, its open task, what tool ran, what it touched and whether it
//! worked). Claude Code's hooks feed it (`pingpong audit --record`) and `pingpong audit` reads it.
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const AUDIT_ROTATE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Unix seconds.
    pub time: u64,
    pub agent: String,
    /// The agent's open task id, or "-" when it has none.
    pub task: String,
    pub tool: String,
    /// The command or file path(s), with newlines and tabs flattened.
    pub detail: String,
    pub ok: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn audit_path() -> PathBuf {
    crate::config::path().with_file_name("audit.log")
}

/// Text as it may be stored and shown: without the secrets in it.
pub fn redact_for_store(text: &str) -> String {
    crate::redact::redact(text)
}

/// The agent's newest open task id, asked of the running window, or "-" when there is none or
/// it doesn't answer within a second.
pub fn open_task_id(agent: &str) -> String {
    if agent.is_empty() {
        return "-".to_string();
    }
    let (tx, rx) = mpsc::channel();
    let name = agent.to_string();
    std::thread::spawn(move || {
        let answer = crate::control::call("tasks", "", format!("agent {name}").as_bytes());
        let _ = tx.send(answer);
    });
    match rx.recv_timeout(Duration::from_secs(1)) {
        Ok(Ok(text)) => task_id_from_tasks_text(&text),
        _ => "-".to_string(),
    }
}

fn task_id_from_tasks_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with("no open tasks") {
        return "-".to_string();
    }
    trimmed.split_whitespace().next().unwrap_or("-").to_string()
}

pub fn record_hook(json: &str, agent: &str, task: &str, now: u64, path: &Path) -> Result<Entry, String> {
    let root = serde_json::from_str::<Value>(json).map_err(|e| format!("invalid hook JSON: {e}"))?;
    if !root.is_object() {
        return Err("hook JSON must be a JSON object".to_string());
    }
    let tool = root.get("tool_name").and_then(Value::as_str).unwrap_or("unknown");
    let event = root.get("hook_event_name").and_then(Value::as_str);
    let failed_flag = root.get("is_error").and_then(Value::as_bool) == Some(true)
        || match root.get("error") {
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Bool(b)) => *b,
            Some(Value::Object(_)) | Some(Value::Array(_)) => true,
            _ => false,
        };
    let ok = match event {
        Some("PostToolUseFailure") => false,
        Some("PostToolUse") => true,
        Some(_) => !failed_flag,
        None => !failed_flag,
    };
    let detail = extract_detail(tool, root.get("tool_input"));
    let task = flat(task);
    let entry = Entry {
        time: now,
        agent: redact_for_store(&flat(agent)),
        task: if task.trim().is_empty() { "-".to_string() } else { redact_for_store(&task) },
        tool: redact_for_store(&flat(tool)),
        detail: redact_for_store(&flat(&detail)),
        ok,
    };
    append_with_limit(path, &entry, AUDIT_ROTATE_BYTES)?;
    Ok(entry)
}

pub fn query(path: &Path, agent: Option<&str>, since_secs: Option<u64>, task: Option<&str>, now: u64) -> Result<Vec<Entry>, String> {
    let cutoff = since_secs.map(|n| now.saturating_sub(n));
    let want_agent = agent.map(str::to_lowercase);
    let want_task = task.map(|t| if t.trim().is_empty() || t == "-" { "-".to_string() } else { t.to_string() });
    let mut out = Vec::new();
    // (old entries come first, as they were written: the rotated file then the current one)
    for file in [rotated_path(path), path.to_path_buf()] {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("can't read {}: {e}", file.display())),
        };
        for line in text.lines() {
            let Some(entry) = parse_line(line) else { continue };
            if let Some(want) = &want_agent {
                if entry.agent.to_lowercase() != *want {
                    continue;
                }
            }
            if let Some(want) = &want_task {
                if entry.task != *want {
                    continue;
                }
            }
            if let Some(cutoff) = cutoff {
                if entry.time < cutoff {
                    continue;
                }
            }
            out.push(entry);
        }
    }
    Ok(out)
}

pub fn shown(entries: &[Entry]) -> String {
    if entries.is_empty() {
        return "no audit entries\n".to_string();
    }
    let mut out = String::new();
    for entry in entries {
        let task = if entry.task.trim().is_empty() { "-".to_string() } else { field(&entry.task) };
        out.push_str(&format!(
            "{}  {}  {}  {}  {}  {}\n",
            format_time(entry.time),
            field(&entry.agent),
            task,
            field(&entry.tool),
            if entry.ok { "ok" } else { "fail" },
            field(&entry.detail),
        ));
    }
    out
}

fn append_with_limit(path: &Path, entry: &Entry, limit: u64) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
    }
    let _lock = acquire_lock(path)?;
    let line = format!("{}\n", write_line(entry));
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size > 0 && (size >= limit || size.saturating_add(line.len() as u64) > limit) {
        let old = rotated_path(path);
        match std::fs::remove_file(&old) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("can't remove {}: {e}", old.display())),
        }
        std::fs::rename(path, &old).map_err(|e| format!("can't rotate {} to {}: {e}", path.display(), old.display()))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
    file.write_all(line.as_bytes()).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(())
}

/// One hook at a time may rotate and append: agents' tool hooks run concurrently. The lock is a
/// sibling file (`audit.log.lock`); a crash leaves one behind, so one older than a minute is taken
/// over rather than blocking every agent's later tool calls.
struct LockGuard(PathBuf);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

fn acquire_lock(path: &Path) -> Result<LockGuard, String> {
    use std::io::ErrorKind;
    use std::time::{Duration, Instant};
    let lock = lock_path(path);
    let started = Instant::now();
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(mut file) => {
                let _ = write!(file, "{}", std::process::id());
                return Ok(LockGuard(lock));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60));
                if stale {
                    let _ = std::fs::remove_file(&lock);
                    continue;
                }
                if started.elapsed() >= Duration::from_secs(5) {
                    return Err(format!("can't lock {}: another hook is still writing it", lock.display()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("can't lock {}: {e}", lock.display())),
        }
    }
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".1");
    PathBuf::from(name)
}

fn write_line(entry: &Entry) -> String {
    let task = if entry.task.trim().is_empty() { "-".to_string() } else { field(&entry.task) };
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        format_time(entry.time),
        entry.time,
        field(&entry.agent),
        task,
        field(&entry.tool),
        if entry.ok { "ok" } else { "fail" },
        field(&entry.detail),
    )
}

fn parse_line(line: &str) -> Option<Entry> {
    let mut parts = line.splitn(7, '\t');
    let _local_time = parts.next()?;
    let time = parts.next()?.parse::<u64>().ok()?;
    let agent = parts.next()?.to_string();
    let task = match parts.next()? {
        "" => "-".to_string(),
        task => task.to_string(),
    };
    let tool = parts.next()?.to_string();
    let ok = match parts.next()? {
        "ok" => true,
        "fail" => false,
        _ => return None,
    };
    let detail = parts.next()?.to_string();
    Some(Entry { time, agent, task, tool, detail, ok })
}

fn field(text: &str) -> String {
    redact_for_store(&flat(text))
}

/// Newlines, carriage returns and tabs become spaces so every entry stays on one tab-separated line.
fn flat(text: &str) -> String {
    text.replace(['\n', '\r', '\t'], " ")
}

fn format_time(time: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(time as i64, 0).single().map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_else(|| time.to_string())
}

fn extract_detail(tool: &str, input: Option<&Value>) -> String {
    if let Some(Value::String(s)) = input {
        if !s.is_empty() {
            return s.clone();
        }
    }
    let source = match input {
        Some(v) if v.is_object() => v,
        _ => return String::new(),
    };
    let mut keys: Vec<&str> = Vec::new();
    match tool {
        "Bash" => keys.push("command"),
        "Edit" | "Write" | "Read" | "MultiEdit" | "NotebookEdit" => {
            keys.push("file_path");
            keys.push("notebook_path");
        }
        "Grep" | "Glob" => {
            let pattern = field_text(source, "pattern");
            let path = field_text(source, "path");
            return match (pattern, path) {
                (Some(p), Some(d)) => format!("{p} in {d}"),
                (Some(p), None) => p,
                (None, Some(d)) => d,
                (None, None) => String::new(),
            };
        }
        _ => {}
    }
    keys.extend(["files", "file_paths", "paths", "path", "command", "url", "query", "pattern", "prompt", "description"]);
    for key in keys {
        if let Some(text) = field_text(source, key) {
            return text;
        }
    }
    if let Some(fields) = source.as_object() {
        for (_, value) in fields {
            if let Value::String(s) = value {
                if !s.is_empty() {
                    return s.clone();
                }
            }
        }
    }
    String::new()
}

fn field_text(obj: &Value, key: &str) -> Option<String> {
    obj.get(key).and_then(text_value).filter(|s| !s.is_empty())
}

fn text_value(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(text_value).filter(|s| !s.is_empty()).collect();
            if parts.is_empty() { None } else { Some(parts.join(", ")) }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pingpong-audit-test-{}-{}-{n}-{name}", std::process::id(), now()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_bash_edit_write_and_failure_hooks() {
        let dir = temp_dir("record");
        let path = dir.join("audit.log");
        let bash = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls -la"}}"#;
        let edit = r#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_input":{"file_path":"/tmp/a.rs","old_string":"x","new_string":"y"}}"#;
        let write = r#"{"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/tmp/b.txt","content":"hi"}}"#;
        let failure = r#"{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_input":{"command":"false"},"error":"exit status 1","is_interrupt":false}"#;

        assert_eq!(
            record_hook(bash, "alice", "task-1", 1_700_000_000, &path).unwrap(),
            Entry { time: 1_700_000_000, agent: "alice".into(), task: "task-1".into(), tool: "Bash".into(), detail: "ls -la".into(), ok: true }
        );
        assert_eq!(
            record_hook(edit, "alice", "task-1", 1_700_000_001, &path).unwrap(),
            Entry { time: 1_700_000_001, agent: "alice".into(), task: "task-1".into(), tool: "Edit".into(), detail: "/tmp/a.rs".into(), ok: true }
        );
        assert_eq!(
            record_hook(write, "alice", "task-1", 1_700_000_002, &path).unwrap(),
            Entry { time: 1_700_000_002, agent: "alice".into(), task: "task-1".into(), tool: "Write".into(), detail: "/tmp/b.txt".into(), ok: true }
        );
        assert_eq!(
            record_hook(failure, "alice", "task-1", 1_700_000_003, &path).unwrap(),
            Entry { time: 1_700_000_003, agent: "alice".into(), task: "task-1".into(), tool: "Bash".into(), detail: "false".into(), ok: false }
        );

        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert!(text.contains("ls -la") && text.contains("/tmp/a.rs") && text.contains("/tmp/b.txt") && text.contains("\tfail\tfalse\n"));
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!(fields.len(), 7, "{line}");
            assert_eq!(fields[1].parse::<u64>().unwrap().to_string(), fields[1]);
            assert!(fields[5] == "ok" || fields[5] == "fail");
        }
        assert_eq!(text.lines().nth(3).unwrap().split('\t').nth(5), Some("fail"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn queries_by_agent_since_task_and_shows_entries() {
        let dir = temp_dir("query");
        let path = dir.join("audit.log");
        let hook = |tool: &str, key: &str, value: &str| {
            format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"{tool}","tool_input":{{"{key}":"{value}"}}}}"#)
        };
        record_hook(&hook("Bash", "command", "ls -la"), "alice", "task-1", 1000, &path).unwrap();
        record_hook(&hook("Edit", "file_path", "/tmp/a.rs"), "Alice", "task-2", 2000, &path).unwrap();
        record_hook(&hook("Write", "file_path", "/tmp/b.txt"), "bob", "task-1", 3000, &path).unwrap();
        record_hook(&hook("Bash", "command", "true"), "carol", "", 4000, &path).unwrap();

        let all = query(&path, None, None, None, 5000).unwrap();
        assert_eq!(all.iter().map(|e| e.time).collect::<Vec<_>>(), vec![1000, 2000, 3000, 4000]);
        assert_eq!(all[3].task, "-");

        let alice = query(&path, Some("ALICE"), None, None, 5000).unwrap();
        assert_eq!(alice.len(), 2);
        assert!(alice.iter().all(|e| e.agent.eq_ignore_ascii_case("alice")));

        let since = query(&path, None, Some(2500), None, 5000).unwrap();
        assert_eq!(since.iter().map(|e| e.time).collect::<Vec<_>>(), vec![3000, 4000]);

        let task = query(&path, None, None, Some("task-1"), 5000).unwrap();
        assert_eq!(task.iter().map(|e| e.time).collect::<Vec<_>>(), vec![1000, 3000]);

        let combined = query(&path, Some("alice"), Some(3500), Some("task-2"), 5000).unwrap();
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].time, 2000);

        assert!(query(&path, None, None, Some("nope"), 5000).unwrap().is_empty());
        assert_eq!(query(&path, None, None, Some("-"), 5000).unwrap().len(), 1);
        assert_eq!(query(&path, None, None, Some(""), 5000).unwrap().len(), 1);
        assert!(query(&dir.join("missing.log"), None, None, None, 5000).unwrap().is_empty());

        let mut with_bad = std::fs::read_to_string(&path).unwrap();
        with_bad.push_str("not a valid line\n");
        std::fs::write(&path, with_bad).unwrap();
        assert_eq!(query(&path, None, None, None, 5000).unwrap().len(), 4);

        let text = shown(&all);
        assert_eq!(text.lines().count(), 4);
        assert!(text.ends_with('\n'));
        assert!(text.contains("  alice  task-1  Bash  ok  ls -la\n"));
        assert!(text.contains("  bob  task-1  Write  ok  /tmp/b.txt\n"));
        assert_eq!(shown(&[]), "no audit entries\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rotates_at_the_limit_keeping_one_old_file() {
        let dir = temp_dir("rotate");
        let path = dir.join("audit.log");
        let entry = |n: u64, detail: &str| Entry {
            time: 1000 + n,
            agent: "alice".into(),
            task: "task-1".into(),
            tool: "Bash".into(),
            detail: detail.into(),
            ok: true,
        };
        let limit = 80;
        append_with_limit(&path, &entry(1, "first command"), limit).unwrap();
        assert!(!rotated_path(&path).exists());

        append_with_limit(&path, &entry(2, "second command"), limit).unwrap();
        let old = rotated_path(&path);
        assert!(old.exists());
        let old_text = std::fs::read_to_string(&old).unwrap();
        let new_text = std::fs::read_to_string(&path).unwrap();
        assert!(old_text.contains("first command") && !old_text.contains("second command"));
        assert!(new_text.contains("second command") && !new_text.contains("first command"));

        append_with_limit(&path, &entry(3, "third command"), limit).unwrap();
        let old_text = std::fs::read_to_string(&old).unwrap();
        let new_text = std::fs::read_to_string(&path).unwrap();
        assert!(old_text.contains("second command") && !old_text.contains("first command"));
        assert!(new_text.contains("third command") && !new_text.contains("second command"));
        assert!(!path.with_file_name("audit.log.2").exists());
        let logs: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(logs.iter().filter(|name| name.starts_with("audit.log")).count(), 2);
        // a query reads the old file and the current one, oldest first
        let both = query(&path, None, None, None, 5000).unwrap();
        assert_eq!(both.iter().map(|e| e.detail.as_str()).collect::<Vec<_>>(), vec!["second command", "third command"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_records_keep_every_entry() {
        let dir = temp_dir("concurrent");
        let path = dir.join("audit.log");
        let threads: Vec<_> = (0..4)
            .map(|worker| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for n in 0..10 {
                        let json = format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{{"command":"w{worker}-{n}"}}}}"#);
                        record_hook(&json, "alice", "task-1", 1000 + worker * 10 + n, &path).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let entries = query(&path, None, None, None, 2000).unwrap();
        assert_eq!(entries.len(), 40, "no hook line was lost");
        for worker in 0..4 {
            for n in 0..10 {
                let detail = format!("w{worker}-{n}");
                assert!(entries.iter().any(|e| e.detail == detail), "missing {detail}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_json_escapes_and_falls_back_on_error_flags() {
        let dir = temp_dir("json");
        let path = dir.join("audit.log");

        let json = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"echo \"hi\"\n\tnext \\ done \u263a","description":"fallback"}}"#;
        let entry = record_hook(json, "alice", "task-1", 100, &path).unwrap();
        assert!(entry.ok);
        assert_eq!(entry.tool, "Bash");
        assert!(!entry.detail.contains('\n') && !entry.detail.contains('\t'));
        assert_eq!(entry.detail, "echo \"hi\"  next \\ done ☺");

        let array = r#"{"hook_event_name":"PostToolUse","tool_name":"Read","tool_input":{"file_paths":["/tmp/a b","/tmp/c"]}}"#;
        let entry = record_hook(array, "alice", "-", 101, &path).unwrap();
        assert_eq!(entry.detail, "/tmp/a b, /tmp/c");
        assert_eq!(entry.task, "-");

        let failed = r#"{"tool_name":"Bash","tool_input":{"command":"bad"},"is_error":true}"#;
        assert!(!record_hook(failed, "alice", "task-1", 102, &path).unwrap().ok);
        let failed = r#"{"tool_name":"Bash","tool_input":{"command":"bad"},"error":"boom"}"#;
        assert!(!record_hook(failed, "alice", "task-1", 103, &path).unwrap().ok);

        assert!(record_hook("not json", "alice", "task-1", 104, &path).is_err());
        assert!(record_hook("[]", "alice", "task-1", 105, &path).is_err());

        let write = r#"{"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"notebook_path":"/tmp/n.ipynb"}}"#;
        assert_eq!(record_hook(write, "alice", "task-1", 106, &path).unwrap().detail, "/tmp/n.ipynb");

        assert_eq!(open_task_id(""), "-");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn task_id_from_tasks_text_takes_first_token_or_none() {
        assert_eq!(task_id_from_tasks_text("desk-1  mew  from you, 2 h ago, taken  fix it\n"), "desk-1");
        assert_eq!(task_id_from_tasks_text("no open tasks for mew\n"), "-");
        assert_eq!(task_id_from_tasks_text(""), "-");
    }
}
