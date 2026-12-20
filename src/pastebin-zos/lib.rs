//! ZOS plugin: the pastebin application, hosted in zos-server.
//!
//! The pastebin is the largest thing this host runs — a paste store, 28
//! compiled-in plugins, a tile host with 185 mounts — and until now zos-server
//! knew it only as a `type: service` entry that forwards HTTP. That answers
//! "what does this daemon say", not "how is this application assembled".
//!
//! This plugin is the second half. Its four verbs are the assembly:
//!
//! - `pastebin_status` — is the app up, and what does it count. `GET /health`
//!   required, `/plugins` and `/api/tiles` best-effort with their failures
//!   listed, plus the mount documents on disk and how many were *produced*
//!   from a zos manifest rather than written by hand;
//! - `pastebin_plugins` — the three inventories and their differences: what the
//!   source registers, what the running app reports, what mounts exist;
//! - `pastebin_config` — the configuration half: every registry entry carrying
//!   a `pastebin` block becomes a mount document, previewed by default and
//!   written only when asked;
//! - `pastebin_compose` — a `composition/1` paste compiled by tile-service, the
//!   compiler that turns a paste into tiles, Nix, Rust, a pipeline and agents.
//!
//! ## FFI interface
//!
//! The convention `zos-server/src/dynamic_plugin.rs` dlopens:
//! - `zos_plugin_name()` → `"pastebin-zos"` (not `pastebin`: the registry's
//!   `pastebin` entry is a service plugin, and zos-server keys its registry by
//!   name, so a second plugin called `pastebin` would replace it),
//! - `zos_plugin_version()` → `"0.1.0"`
//! - `zos_plugin_description()` → one line
//! - `zos_plugin_init(config_json)` → handle
//! - `zos_plugin_destroy(handle)` / `zos_plugin_free_string(ptr)`
//! - `zos_plugin_invoke(handle, operation, input)` → JSON
//!
//! `config_json` is the manifest's `config` object and every key is optional:
//!
//! ```json
//! { "base": "http://127.0.0.1:8090", "compiler": "http://127.0.0.1:8870",
//!   "registry": "…/zos-plugin-registry.json", "source": "…/pastebin/src",
//!   "mounts": "…/tiles/mounts" }
//! ```
//!
//! Unset keys fall back to an environment variable and then to a path that
//! exists on this host, and every answer names the paths it used (`resolved`),
//! so an answer from a plugin loaded in a different process is never ambiguous.
//!
//! Every operation answers `{"ok": true, …}` or `{"ok": false, "error": "…"}`
//! — never a panic across the boundary, because a panic unwinding into
//! zos-server would take the server down over one unreadable file.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub mod compose;
pub mod http;
pub mod inventory;
pub mod logs;
pub mod mounts;

pub const NAME: &str = "pastebin-zos";
pub const VERSION: &str = "0.1.0";
pub const DESCRIPTION: &str = "pastebin — the application as a plugin: status, the plugin inventory across source/live/mounts, mount configuration produced from zos manifests, composition";

const DEFAULT_BASE: &str = "http://127.0.0.1:8090";
const DEFAULT_COMPILER: &str = "http://127.0.0.1:8870";
const DEFAULT_MOUNTS: &str = "/mnt/data3/kant/pastebin-cidrefs/tiles/mounts";

/// Where every verb reads from. Resolved once per call, not at `init`, so a
/// file that appears after the server started is seen.
#[derive(Clone, Debug)]
pub struct Paths {
    pub base: String,
    pub compiler: String,
    pub registry: String,
    pub source: String,
    pub mounts: String,
}

impl Paths {
    pub fn as_json(&self) -> Value {
        json!({
            "base": self.base,
            "compiler": self.compiler,
            "registry": self.registry,
            "source": self.source,
            "mounts": self.mounts,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    base: Option<String>,
    compiler: Option<String>,
    registry: Option<String>,
    source: Option<String>,
    mounts: Option<String>,
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn zos_plugin_name() -> *const c_char {
    c"pastebin-zos".as_ptr()
}

#[no_mangle]
pub extern "C" fn zos_plugin_version() -> *const c_char {
    c"0.1.0".as_ptr()
}

#[no_mangle]
pub extern "C" fn zos_plugin_description() -> *const c_char {
    c"pastebin — the application as a plugin: status, plugin inventory, mount configuration produced from zos manifests, composition".as_ptr()
}

/// Parse the manifest's `config`. Every key is optional; a malformed JSON is a
/// refusal with the reason, because an init that silently ignored a typo'd
/// config would answer for paths the operator did not name.
#[no_mangle]
pub extern "C" fn zos_plugin_init(config_json: *const c_char) -> *mut c_void {
    let config = std::panic::catch_unwind(|| {
        let raw = if config_json.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(config_json) }
                .to_string_lossy()
                .into_owned()
        };
        build_config(&raw)
    });
    match config {
        Ok(Ok(config)) => Box::into_raw(Box::new(config)) as *mut c_void,
        Ok(Err(e)) => {
            eprintln!("pastebin-zos: init refused: {e}");
            std::ptr::null_mut()
        }
        Err(_) => {
            eprintln!("pastebin-zos: init panicked");
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_destroy(handle: *mut c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle as *mut Config) });
    }
}

#[no_mangle]
pub extern "C" fn zos_plugin_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}

/// `""` and `"{}"` are defaults (the pastebin's tile host sends `{}`); anything
/// else has to be a JSON object of strings.
pub fn build_config(raw: &str) -> Result<Config, String> {
    if raw.trim().is_empty() {
        return Ok(Config::default());
    }
    let value: Value =
        serde_json::from_str(raw).map_err(|e| format!("config is not JSON: {e}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "config is not an object".to_string())?;
    let pick = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(other) => Err(format!("config {key} must be a string, got {other}")),
        }
    };
    Ok(Config {
        base: pick("base")?,
        compiler: pick("compiler")?,
        registry: pick("registry")?,
        source: pick("source")?,
        mounts: pick("mounts")?,
    })
}

// ---------------------------------------------------------------------------
// Verbs
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn zos_plugin_invoke(
    handle: *mut c_void,
    operation: *const c_char,
    input: *const c_char,
) -> *mut c_char {
    let answer = std::panic::catch_unwind(|| {
        if handle.is_null() {
            return error("no handle: zos_plugin_init refused this plugin's config");
        }
        let config = unsafe { &*(handle as *const Config) };
        let operation = read_string(operation);
        let input = read_string(input);
        match run(config, &operation, &input) {
            Ok(value) => value,
            Err(e) => error(&e),
        }
    })
    .unwrap_or_else(|_| error("the plugin panicked; no answer"));

    match CString::new(answer.to_string()) {
        Ok(text) => text.into_raw(),
        Err(_) => CString::new(r#"{"ok":false,"error":"answer contains a NUL"}"#)
            .expect("literal")
            .into_raw(),
    }
}

fn read_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn error(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

pub fn run(config: &Config, command: &str, input: &str) -> Result<Value, String> {
    let paths = resolve(config);
    match command {
        "pastebin_status" => inventory::status(&paths),
        "pastebin_plugins" => inventory::plugins(&paths),
        "pastebin_config" => {
            let opts = mounts::parse_write_opts(input, &paths)?;
            mounts::apply(&paths, &opts)
        }
        "pastebin_compose" => compose::compose(&paths, input),
        "pastebin_logs" => logs::logs(&paths, input),
        "pastebin_bug_report" => logs::bug_report(&paths, input),
        "pastebin_bug_reports" => logs::bug_reports(&paths, input),
        "pastebin_log_append" => logs::append(&paths, input),
        other => Err(format!(
            "unknown command: {other} (known: pastebin_status, pastebin_plugins, \
             pastebin_config, pastebin_compose, pastebin_logs, \
             pastebin_bug_report, pastebin_bug_reports, pastebin_log_append)"
        )),
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Resolve every source, config first, then an environment variable, then a
/// path this host has — and report which one was used in the answer.
pub fn resolve(config: &Config) -> Paths {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());

    let base = first(config.base.clone(), "PASTEBIN_BASE").unwrap_or(DEFAULT_BASE.to_string());
    let compiler =
        first(config.compiler.clone(), "TILE_SERVICE_URL").unwrap_or(DEFAULT_COMPILER.to_string());

    let registry_candidates = [
        format!("{home}/zos-server/plugins/zos-plugin-registry.json"),
        "/home/mdupont/zos-server/plugins/zos-plugin-registry.json".to_string(),
    ];
    let registry = config
        .registry
        .clone()
        .or_else(|| std::env::var("ZOS_PLUGIN_REGISTRY").ok())
        .or_else(|| existing(&registry_candidates))
        .unwrap_or_else(|| registry_candidates[0].clone());

    let source_candidates = [
        format!("{home}/projects/pastebin/src"),
        "/mnt/data3/projects_real/pastebin/src".to_string(),
        "/home/mdupont/projects/pastebin/src".to_string(),
    ];
    let source = config
        .source
        .clone()
        .or_else(|| std::env::var("PASTEBIN_SOURCE").ok())
        .or_else(|| existing(&source_candidates))
        .unwrap_or_else(|| source_candidates[0].clone());

    // KANT_TILE_MOUNTS is a colon-separated list in both places it can be set:
    // a config value that copies the variable keeps its meaning, first wins.
    let mounts = config
        .mounts
        .clone()
        .or_else(|| std::env::var("KANT_TILE_MOUNTS").ok())
        .map(|value| {
            value
                .split(':')
                .map(str::trim)
                .find(|p| !p.is_empty())
                .unwrap_or(DEFAULT_MOUNTS)
                .to_string()
        })
        .unwrap_or(DEFAULT_MOUNTS.to_string());

    Paths {
        base: base.trim_end_matches('/').to_string(),
        compiler: compiler.trim_end_matches('/').to_string(),
        registry,
        source,
        mounts,
    }
}

fn first(configured: Option<String>, env: &str) -> Option<String> {
    configured.or_else(|| std::env::var(env).ok())
}

fn existing(candidates: &[String]) -> Option<String> {
    candidates
        .iter()
        .find(|path| Path::new(path).exists())
        .cloned()
}

/// A short, stable description of a path for an error message.
pub fn describe(path: &str) -> String {
    match PathBuf::from(path).canonicalize() {
        Ok(real) => real.display().to_string(),
        Err(_) => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_optional_and_strict_about_types() {
        assert!(build_config("").is_ok());
        assert!(build_config("{}").is_ok());
        assert_eq!(
            build_config(r#"{"base":"http://127.0.0.1:9999"}"#)
                .unwrap()
                .base
                .as_deref(),
            Some("http://127.0.0.1:9999")
        );
        assert!(build_config("not json").is_err());
        assert!(build_config("[1,2]").is_err());
        let err = build_config(r#"{"base": 7}"#).unwrap_err();
        assert!(err.contains("must be a string"), "got: {err}");
    }

    #[test]
    fn resolution_prefers_config_then_env_then_a_path_that_exists() {
        let config = build_config(
            r#"{"base":"http://127.0.0.1:9000/","compiler":"http://127.0.0.1:9001/"}"#,
        )
        .unwrap();
        let paths = resolve(&config);
        assert_eq!(paths.base, "http://127.0.0.1:9000", "trailing slash is trimmed");
        assert_eq!(paths.compiler, "http://127.0.0.1:9001");

        // No config: the defaults, and every source named in the answer.
        let paths = resolve(&Config::default());
        assert_eq!(paths.base, DEFAULT_BASE);
        assert_eq!(paths.compiler, DEFAULT_COMPILER);
        assert!(paths.registry.ends_with("zos-plugin-registry.json"));
        assert!(!paths.mounts.is_empty());
        let json = paths.as_json();
        assert_eq!(json["registry"], Value::String(paths.registry.clone()));
    }

    #[test]
    fn a_mounts_env_is_colon_separated_and_the_first_wins() {
        let config = build_config(r#"{"mounts":"/a:/b"}"#).unwrap();
        assert_eq!(resolve(&config).mounts, "/a");
    }

    #[test]
    fn the_verbs_are_named_in_the_unknown_command_error() {
        let err = run(&Config::default(), "pastebin_explode", "").unwrap_err();
        assert!(err.contains("pastebin_status"), "got: {err}");
        assert!(err.contains("pastebin_config"), "got: {err}");
        assert!(err.contains("pastebin_compose"), "got: {err}");
    }

    #[test]
    fn the_plugin_is_not_called_pastebin() {
        // zos-server keys its registry by plugin name; `pastebin` is already
        // the service entry, and a second plugin with that name would replace
        // it and take the paste-* commands with it.
        assert_eq!(NAME, "pastebin-zos");
        assert_ne!(unsafe { std::ffi::CStr::from_ptr(zos_plugin_name()) }
            .to_str()
            .unwrap(),
        "pastebin");
    }

    #[test]
    fn init_takes_the_empty_config_the_pastebin_tile_sends() {
        let handle = zos_plugin_init(c"{}".as_ptr());
        assert!(!handle.is_null());
        zos_plugin_destroy(handle);
        assert!(zos_plugin_init(c"nope".as_ptr()).is_null());
    }
}
