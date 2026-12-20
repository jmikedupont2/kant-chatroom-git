//! Telemetry and bug reports for the pastebin-zos tile.
//!
//! Two operations, both appended to `run()` in lib.rs:
//!
//! - `pastebin_logs` — read the tail of the API call log (JSONL, one record
//!   per line). Input `{"limit": N}` (default 50). The log file is
//!   `$ZOS_API_LOGS` else `/mnt/data3/kant/api-logs.jsonl`.
//! - `pastebin_bug_report` — append one bug report to the bug report log.
//!   Input `{"title": "...", "description": "...", "category": "bug|feature|docs",
//!   "severity": "critical|high|medium|low"}`. Reports are appended to
//!   `$ZOS_BUG_REPORTS` else `/mnt/data3/kant/bug-reports.jsonl`.
//!
//! Every record carries a UTC timestamp and the answer is `{"ok": true, …}`
//! or `{"ok": false, "error": "…"}` — the same contract as every other op.

use serde_json::{json, Value};
use std::io::Write;

use crate::Paths;

const DEFAULT_LOGS: &str = "/mnt/data3/kant/api-logs.jsonl";
const DEFAULT_BUGS: &str = "/mnt/data3/kant/bug-reports.jsonl";
const MAX_LIMIT: usize = 500;

fn logs_path() -> String {
    std::env::var("ZOS_API_LOGS").unwrap_or_else(|_| DEFAULT_LOGS.to_string())
}

fn bugs_path() -> String {
    std::env::var("ZOS_BUG_REPORTS").unwrap_or_else(|_| DEFAULT_BUGS.to_string())
}

fn now_utc() -> String {
    // ISO-8601 UTC, second precision — good enough for a log line.
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map(|secs| {
            // days since epoch -> civil date (Howard Hinnant's algorithm)
            let days = secs / 86_400;
            let secs_of_day = secs % 86_400;
            let z = days as i64 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let y = if m <= 2 { y + 1 } else { y };
            let h = secs_of_day / 3600;
            let min = (secs_of_day % 3600) / 60;
            let s = secs_of_day % 60;
            format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
        })
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// `pastebin_logs` — the tail of the API call log.
pub fn logs(_paths: &Paths, input: &str) -> Result<Value, String> {
    let limit = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|v| v.get("limit").and_then(Value::as_u64))
        .map(|n| (n as usize).min(MAX_LIMIT))
        .unwrap_or(50);

    let path = logs_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => String::new(), // no log yet — empty view, not an error
    };

    let mut entries: Vec<Value> = Vec::new();
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(v) => entries.push(v),
            Err(_) => entries.push(json!({ "raw": line, "parse_error": true })),
        }
        if entries.len() >= limit {
            break;
        }
    }
    let total = text.lines().filter(|l| !l.trim().is_empty()).count();

    Ok(json!({
        "ok": true,
        "path": path,
        "total": total,
        "returned": entries.len(),
        "limit": limit,
        "entries": entries,
    }))
}

/// `pastebin_bug_report` — append one report and confirm it.
pub fn bug_report(_paths: &Paths, input: &str) -> Result<Value, String> {
    let input: Value = serde_json::from_str(input)
        .map_err(|e| format!("input is not JSON: {e}"))?;

    let title = input
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or("missing field: title")?;
    if title.trim().is_empty() {
        return Err("title is empty".into());
    }
    let description = input
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let category = input
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("bug")
        .to_string();
    let severity = input
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("medium")
        .to_string();

    let record = json!({
        "ts": now_utc(),
        "title": title,
        "description": description,
        "category": category,
        "severity": severity,
        "reporter": input.get("reporter").and_then(Value::as_str).unwrap_or("zos"),
    });

    let path = bugs_path();
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("cannot open {path}: {e}"))?;
    let line = format!("{}\n", record);
    file.write_all(line.as_bytes())
        .map_err(|e| format!("cannot append to {path}: {e}"))?;

    Ok(json!({
        "ok": true,
        "recorded": record,
        "path": path,
    }))
}

/// `pastebin_bug_reports` — read the recorded reports, newest first.
pub fn bug_reports(_paths: &Paths, input: &str) -> Result<Value, String> {
    let limit = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|v| v.get("limit").and_then(Value::as_u64))
        .map(|n| (n as usize).min(MAX_LIMIT))
        .unwrap_or(50);

    let path = bugs_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();

    let mut entries: Vec<Value> = Vec::new();
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(v) => entries.push(v),
            Err(_) => entries.push(json!({ "raw": line, "parse_error": true })),
        }
        if entries.len() >= limit {
            break;
        }
    }
    let total = text.lines().filter(|l| !l.trim().is_empty()).count();

    Ok(json!({
        "ok": true,
        "path": path,
        "total": total,
        "returned": entries.len(),
        "limit": limit,
        "reports": entries,
    }))
}

/// `pastebin_log_append` — let a caller (the tile page, a script) add one
/// API call record to the telemetry log. Input is any JSON object; the op
/// only adds `ts` if it is missing.
pub fn append(_paths: &Paths, input: &str) -> Result<Value, String> {
    let mut record: Value = serde_json::from_str(input)
        .map_err(|e| format!("input is not JSON: {e}"))?;
    if !record.is_object() {
        return Err("input must be a JSON object".into());
    }
    let map = record.as_object_mut().unwrap();
    if !map.contains_key("ts") {
        map.insert("ts".into(), json!(now_utc()));
    }

    let path = logs_path();
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("cannot open {path}: {e}"))?;
    let line = format!("{}\n", record);
    file.write_all(line.as_bytes())
        .map_err(|e| format!("cannot append to {path}: {e}"))?;

    Ok(json!({ "ok": true, "recorded": record, "path": path }))
}
