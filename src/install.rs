use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::backend::LocalMemoriesBackend;
use crate::path::path_is_inside;

pub const DEFAULT_MAGPIE_BIN: &str = "/Applications/magpie.app/Contents/MacOS/magpie";
pub const DEFAULT_TARGET_AGENTS: &str = "agy,antigravity,claude,claude-desktop,dsh,hermes";
#[cfg(windows)]
const BINARY_NAME: &str = "codex-memory-bridge.exe";
#[cfg(not(windows))]
const BINARY_NAME: &str = "codex-memory-bridge";

pub fn default_magpie_bin() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let com = PathBuf::from(&local_app_data)
                .join("Programs")
                .join("magpie")
                .join("magpie.com");
            if com.is_file() {
                return com;
            }
            let exe = PathBuf::from(&local_app_data)
                .join("Programs")
                .join("magpie")
                .join("magpie.exe");
            if exe.is_file() {
                return exe;
            }
        }
        PathBuf::from("magpie")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(DEFAULT_MAGPIE_BIN)
    }
}
const HOOK_COMMAND_MARKER: &str = "codex-memory-bridge";
const HOOK_SUBCMD_MARKER: &str = "prompt-inject";
const SKILL_OWNERSHIP_MARKER: &str = "codex-memory MCP server";
const EMBEDDED_SKILL_MD: &str = include_str!("../skills/codex-memory/SKILL.md");

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub home_dir: PathBuf,
    pub codex_home: PathBuf,
    pub memories_root_override: Option<PathBuf>,
    pub binary_path: PathBuf,
    pub cache_dir: PathBuf,
    pub magpie_bin: PathBuf,
    pub target_agents: String,
    pub read_only: bool,
    pub exclude_skysight: bool,
    pub no_redact: bool,
    pub skip_magpie: bool,
    pub dry_run: bool,
}

impl InstallOptions {
    /// Builds the forwarded global CLI flags (`--read-only`, `--exclude-skysight`, etc.)
    /// so installed MCP entries and SessionStart hooks strictly honor install-time safety options.
    pub fn forwarded_flags(&self) -> Vec<String> {
        let mut flags = Vec::new();
        let default_codex = self.home_dir.join(".codex");
        if self.codex_home != default_codex {
            flags.push("--codex-home".into());
            flags.push(self.codex_home.display().to_string());
        }
        if let Some(ref mr) = self.memories_root_override {
            flags.push("--memories-root".into());
            flags.push(mr.display().to_string());
        }
        let default_cache = self.home_dir.join(".cache/codex-memory-bridge");
        if self.cache_dir != default_cache {
            flags.push("--cache-dir".into());
            flags.push(self.cache_dir.display().to_string());
        }
        if self.read_only {
            flags.push("--read-only".into());
        }
        if self.exclude_skysight {
            flags.push("--exclude-skysight".into());
        }
        if self.no_redact {
            flags.push("--no-redact".into());
        }
        flags
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TakeoverBackup {
    pub installed_at: String,
    #[serde(default)]
    pub binary_link_created: Option<String>,
    #[serde(default)]
    pub magpie_mcp_created: bool,
    #[serde(default)]
    pub magpie_skill_created: bool,
    #[serde(default)]
    pub hermes_configs: BTreeMap<String, HermesMemoryBackup>,
    #[serde(default)]
    pub claude_settings: Option<ClaudeSettingsBackup>,
    #[serde(default)]
    pub antigravity_hooks: Option<AntigravityHooksBackup>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HermesMemoryBackup {
    pub had_memory_section: bool,
    pub had_inline_memory_flow: Option<String>,
    pub memory_enabled: Option<String>,
    pub user_profile_enabled: Option<String>,
    pub nudge_interval: Option<String>,
    #[serde(default)]
    pub added_mcp_entry: bool,
    #[serde(default)]
    pub added_skill_link: Option<String>,
    #[serde(default)]
    pub added_skill_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaudeSettingsBackup {
    pub path: String,
    #[serde(default = "default_true")]
    pub file_existed: bool,
    pub had_auto_memory_enabled: bool,
    pub prev_auto_memory_enabled: Option<Value>,
    #[serde(default)]
    pub installed_hook_command: String,
    #[serde(default)]
    pub replaced_prev_command: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityHooksBackup {
    pub path: String,
    pub file_existed: bool,
    #[serde(default)]
    pub group_existed: bool,
    #[serde(default)]
    pub installed_hook_command: String,
    #[serde(default)]
    pub replaced_prev_command: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallReport {
    pub dry_run: bool,
    pub binary_link: String,
    pub magpie_registered: bool,
    pub actions: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusReport {
    pub memories_root: String,
    pub memories_root_exists: bool,
    pub memory_summary_exists: bool,
    pub skysight_summary_count: usize,
    pub pending_ad_hoc_notes: usize,
    pub binary_link_ok: bool,
    pub backup_exists: bool,
    pub agents: Vec<AgentStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentStatus {
    pub agent: String,
    pub config_path: String,
    pub detected: bool,
    pub mcp_registered: bool,
    pub native_memory_taken_over: bool,
    pub startup_hook_installed: bool,
    pub notes: String,
}

pub fn backup_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("takeover_backup.json")
}

/// Distinguishes cleanly between missing backup (`Ok(None)`), unreadable I/O error (`Err`),
/// and corrupted JSON (`Err`) so we never silently discard an existing rollback record.
fn load_backup_strict(cache_dir: &Path) -> Result<Option<TakeoverBackup>, String> {
    let p = backup_path(cache_dir);
    match fs::read_to_string(&p) {
        Ok(raw) => serde_json::from_str::<TakeoverBackup>(&raw)
            .map(Some)
            .map_err(|e| format!("corrupted rollback backup at {}: {e}", p.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("unable to read rollback backup {}: {err}", p.display())),
    }
}

fn write_exclusive_temp_and_rename(target: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create parent dir {}: {e}", parent.display()))?;
    }
    let pid = std::process::id();
    let base_name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let mut chosen_tmp = None;
    for attempt in 0u32..32 {
        let candidate = target.with_file_name(format!(".{base_name}.tmp.{pid}.{attempt}"));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        match opts.open(&candidate) {
            Ok(mut f) => {
                use std::io::Write;
                if let Err(e) = f.write_all(bytes).and_then(|_| f.flush()) {
                    let _ = fs::remove_file(&candidate);
                    return Err(format!("write temp {}: {e}", candidate.display()));
                }
                chosen_tmp = Some(candidate);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("create temp {}: {err}", candidate.display())),
        }
    }
    let tmp = chosen_tmp.ok_or_else(|| format!("unable to allocate temp file for {}", target.display()))?;
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), target.display())
    })?;
    Ok(())
}

fn save_backup(cache_dir: &Path, backup: &TakeoverBackup) -> Result<(), String> {
    let target = backup_path(cache_dir);
    let bytes = serde_json::to_vec_pretty(backup).map_err(|e| e.to_string())?;
    write_exclusive_temp_and_rename(&target, &bytes, 0o600)
}

/// Atomically writes `content` while:
/// - refusing to overwrite a symlinked target file;
/// - creating the temp file exclusively with the exact target Unix permissions from birth
///   (zero temporary world-readable window!).
fn atomic_write_preserving_perms(path: &Path, content: &str, default_mode: u32) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to overwrite symlinked config file '{}'; resolve or edit the real target instead",
                path.display()
            ));
        }
    }

    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::symlink_metadata(path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(default_mode)
    };
    #[cfg(not(unix))]
    let mode = default_mode;

    write_exclusive_temp_and_rename(path, content.as_bytes(), mode)
}

/// Shell-quoting so executable paths and flags with spaces work in `SessionStart` hooks
/// across both POSIX (`sh -c`) and Windows (`cmd.exe` / PowerShell).
pub fn shell_quote(s: &str) -> String {
    #[cfg(windows)]
    {
        if !s.is_empty()
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'/' | b'\\' | b'-' | b'_' | b'.' | b':' | b'@')
            })
        {
            return s.to_string();
        }
        format!("\"{}\"", s.replace('"', "\\\""))
    }
    #[cfg(not(windows))]
    {
        if !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':' | b'@'))
        {
            return s.to_string();
        }
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn build_hook_command(invoke_bin: &str, forwarded_flags: &[String], format_name: &str) -> String {
    let mut parts = vec![shell_quote(invoke_bin)];
    for flag in forwarded_flags {
        parts.push(shell_quote(flag));
    }
    parts.push("prompt-inject".to_string());
    parts.push("--format".to_string());
    parts.push(format_name.to_string());
    parts.join(" ")
}

fn validate_target_agents(agents_csv: &str) -> Result<Vec<String>, String> {
    let mut parsed = Vec::new();
    for raw in agents_csv.split(',') {
        let agent = raw.trim();
        if agent.is_empty() {
            continue;
        }
        let lower = agent.to_ascii_lowercase();
        if lower == "codex" || lower.starts_with("codex@") {
            return Err(format!(
                "refusing to include '{agent}' in --agents: Codex owns ~/.codex/memories/ natively and must remain untouched"
            ));
        }
        parsed.push(agent.to_string());
    }
    if parsed.is_empty() {
        return Err("--agents must specify at least one non-Codex agent".to_string());
    }
    Ok(parsed)
}

fn validate_cache_outside_codex(opts: &InstallOptions) -> Result<(), String> {
    if path_is_inside(&opts.cache_dir, &opts.codex_home) {
        return Err(format!(
            "refusing to store bridge backup/cache inside CODEX_HOME ('{}' is inside '{}')",
            opts.cache_dir.display(),
            opts.codex_home.display()
        ));
    }
    if let Some(ref mr) = opts.memories_root_override {
        if path_is_inside(&opts.cache_dir, mr) {
            return Err(format!(
                "refusing to store bridge backup/cache inside memories_root ('{}')",
                mr.display()
            ));
        }
    }
    Ok(())
}

/// Installs `codex-memory-bridge`, syncs MCP + Skill through Magpie Library (excluding Codex),
/// and takes over every detected non-Codex agent's conflicting native memory system ONLY after
/// verifying replacement MCP access is genuinely available, persisting rollback checkpoints
/// BEFORE each mutation.
pub fn run_install(opts: &InstallOptions) -> Result<InstallReport, String> {
    // Upfront safety gates (ZERO filesystem mutation before passing all checks!)
    let target_agents_list = validate_target_agents(&opts.target_agents)?;
    let target_agents_norm = target_agents_list.join(",");
    validate_cache_outside_codex(opts)?;

    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let forwarded_flags = opts.forwarded_flags();

    let mut backup = match load_backup_strict(&opts.cache_dir)? {
        Some(existing) => existing,
        None => TakeoverBackup {
            installed_at: Local::now().to_rfc3339(),
            ..Default::default()
        },
    };

    // Helper: persist backup BEFORE mutating any config file.
    let persist_checkpoint = |bk: &TakeoverBackup| -> Result<(), String> {
        if !opts.dry_run {
            save_backup(&opts.cache_dir, bk)?;
        }
        Ok(())
    };

    // 1. Symlink (Unix) or copy (Windows) binary safely (NEVER delete an unrelated foreign binary!)
    let local_bin_dir = opts.home_dir.join(".local").join("bin");
    let link_path = local_bin_dir.join(BINARY_NAME);
    let resolved_binary =
        fs::canonicalize(&opts.binary_path).unwrap_or_else(|_| opts.binary_path.clone());
    let resolved_link = fs::canonicalize(&link_path).ok();

    if resolved_link.as_deref() != Some(resolved_binary.as_path()) && resolved_binary != link_path {
        #[cfg(unix)]
        match fs::symlink_metadata(&link_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let existing_target = fs::read_link(&link_path).ok();
                    let already_ours = existing_target.as_deref() == Some(resolved_binary.as_path())
                        || backup.binary_link_created.as_deref() == Some(link_path.to_str().unwrap_or(""));
                    if !already_ours {
                        return Err(format!(
                            "refusing to overwrite existing symlink '{}' pointing to {:?}; remove it manually or invoke that binary directly",
                            link_path.display(),
                            existing_target
                        ));
                    }
                    if existing_target.as_deref() != Some(resolved_binary.as_path()) {
                        if opts.dry_run {
                            actions.push(format!(
                                "[dry-run] update symlink {} -> {}",
                                link_path.display(),
                                resolved_binary.display()
                            ));
                        } else {
                            let tmp_link = local_bin_dir.join(format!(
                                ".codex-memory-bridge.link.{}",
                                std::process::id()
                            ));
                            let _ = fs::remove_file(&tmp_link);
                            std::os::unix::fs::symlink(&resolved_binary, &tmp_link)
                                .map_err(|e| format!("create temp symlink failed: {e}"))?;
                            fs::rename(&tmp_link, &link_path)
                                .map_err(|e| format!("atomic replace symlink failed: {e}"))?;
                            actions.push(format!(
                                "updated symlink {} -> {}",
                                link_path.display(),
                                resolved_binary.display()
                            ));
                        }
                    }
                } else {
                    return Err(format!(
                        "refusing to delete existing non-symlink file at '{}'; move it aside manually before installing",
                        link_path.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if opts.dry_run {
                    actions.push(format!(
                        "[dry-run] symlink {} -> {}",
                        link_path.display(),
                        resolved_binary.display()
                    ));
                } else {
                    fs::create_dir_all(&local_bin_dir).map_err(|e| e.to_string())?;
                    backup.binary_link_created = Some(link_path.display().to_string());
                    persist_checkpoint(&backup)?;
                    std::os::unix::fs::symlink(&resolved_binary, &link_path)
                        .map_err(|e| format!("symlink failed: {e}"))?;
                    actions.push(format!(
                        "linked {} -> {}",
                        link_path.display(),
                        resolved_binary.display()
                    ));
                }
            }
            Err(err) => return Err(format!("stat {}: {err}", link_path.display())),
        }

        #[cfg(windows)]
        {
            let already_ours = backup.binary_link_created.as_deref()
                == Some(link_path.to_str().unwrap_or(""));
            if link_path.exists() && !already_ours {
                return Err(format!(
                    "refusing to overwrite existing binary at '{}'; remove it manually or invoke it directly",
                    link_path.display()
                ));
            }
            if opts.dry_run {
                actions.push(format!(
                    "[dry-run] copy {} -> {}",
                    resolved_binary.display(),
                    link_path.display()
                ));
            } else {
                fs::create_dir_all(&local_bin_dir).map_err(|e| e.to_string())?;
                backup.binary_link_created = Some(link_path.display().to_string());
                persist_checkpoint(&backup)?;
                let tmp_bin = local_bin_dir.join(format!(
                    ".codex-memory-bridge.{}.tmp.exe",
                    std::process::id()
                ));
                fs::copy(&resolved_binary, &tmp_bin)
                    .map_err(|e| format!("copy binary failed: {e}"))?;
                fs::rename(&tmp_bin, &link_path).map_err(|e| {
                    let _ = fs::remove_file(&tmp_bin);
                    format!("install binary failed: {e}")
                })?;
                actions.push(format!(
                    "installed binary {} -> {}",
                    resolved_binary.display(),
                    link_path.display()
                ));
            }
        }
    }

    let invoke_bin = if link_path.exists() || opts.dry_run {
        link_path.display().to_string()
    } else {
        resolved_binary.display().to_string()
    };

    // Snapshot isolated empty-MCP Hermes profiles (those with `mcp_servers: {}`) BEFORE Magpie runs
    // so explicit profile targets cannot bypass isolation.
    let root_hermes_cfg = opts.home_dir.join(".hermes/config.yaml");
    let isolated_hermes_profiles: std::collections::BTreeSet<PathBuf> =
        discover_hermes_configs(&opts.home_dir)
            .into_iter()
            .filter(|p| {
                *p != root_hermes_cfg
                    && fs::read_to_string(p)
                        .map(|s| hermes_has_empty_mcp_servers(&s))
                        .unwrap_or(false)
            })
            .collect();

    // 2. Magpie Library unified registration (strict exit-code & ownership checks!)
    let mut magpie_registered = false;
    let magpie_skill_dir = opts
        .home_dir
        .join(".config")
        .join("magpie")
        .join("library")
        .join("skills")
        .join("codex-memory");
    let magpie_skill_file = magpie_skill_dir.join("SKILL.md");

    if !opts.skip_magpie {
        if !opts.magpie_bin.is_file() {
            return Err(format!(
                "Magpie binary not found at {}; pass --skip-magpie only if MCP is already configured manually",
                opts.magpie_bin.display()
            ));
        }

        // Ownership check for existing `codex-memory` Skill in Magpie Library
        if magpie_skill_file.is_file() {
            let existing = fs::read_to_string(&magpie_skill_file).map_err(|e| e.to_string())?;
            if !existing.contains(SKILL_OWNERSHIP_MARKER) && !backup.magpie_skill_created {
                return Err(format!(
                    "refusing to overwrite foreign Skill at '{}' that does not belong to codex-memory-bridge",
                    magpie_skill_file.display()
                ));
            }
        }

        // Ownership check for existing `codex-memory` MCP in Magpie Library
        let show_out = Command::new(&opts.magpie_bin)
            .args(["library", "mcp", "show", "codex-memory"])
            .output()
            .map_err(|e| format!("failed to run magpie: {e}"))?;
        let existing_mcp_owned = if show_out.status.success() {
            let stdout = String::from_utf8_lossy(&show_out.stdout);
            if let Ok(v) = serde_json::from_str::<Value>(&stdout) {
                let cmd = v.get("command").and_then(Value::as_str).unwrap_or("");
                if !cmd.contains("codex-memory-bridge") {
                    return Err(format!(
                        "refusing to hijack foreign Magpie MCP 'codex-memory' (existing command: '{cmd}')"
                    ));
                }
                true
            } else {
                false
            }
        } else {
            false
        };

        if opts.dry_run {
            actions.push(format!(
                "[dry-run] register codex-memory MCP (--local) and Skill via Magpie for [{}]",
                target_agents_norm
            ));
            magpie_registered = true;
        } else {
            if !magpie_skill_file.exists() {
                backup.magpie_skill_created = true;
            }
            if !existing_mcp_owned {
                backup.magpie_mcp_created = true;
            }
            persist_checkpoint(&backup)?;

            atomic_write_preserving_perms(&magpie_skill_file, EMBEDDED_SKILL_MD, 0o644)?;

            // Remove our own prior MCP entry before re-adding so forwarded flags are updated cleanly
            if existing_mcp_owned {
                run_cmd_checked(
                    &opts.magpie_bin,
                    &["library", "mcp", "rm", "codex-memory"],
                    "magpie library mcp rm codex-memory",
                )?;
            }

            let mut add_args: Vec<String> = vec![
                "library".into(),
                "mcp".into(),
                "add".into(),
                "codex-memory".into(),
                format!("agents={target_agents_norm}"),
                "--local".into(),
                "--".into(),
                invoke_bin.clone(),
            ];
            add_args.extend(forwarded_flags.iter().cloned());
            add_args.push("mcp".into());

            // Fallback to positional command form if magpie rejects `--` before command
            let add_res = Command::new(&opts.magpie_bin)
                .args(&add_args)
                .output()
                .map_err(|e| format!("failed to execute magpie: {e}"))?;
            if !add_res.status.success() {
                let mut pos_args: Vec<String> = vec![
                    "library".into(),
                    "mcp".into(),
                    "add".into(),
                    "codex-memory".into(),
                    invoke_bin.clone(),
                ];
                pos_args.extend(forwarded_flags.iter().cloned());
                pos_args.push("mcp".into());
                pos_args.push(format!("agents={target_agents_norm}"));
                pos_args.push("--local".into());
                let pos_refs: Vec<&str> = pos_args.iter().map(String::as_str).collect();
                run_cmd_checked(&opts.magpie_bin, &pos_refs, "magpie library mcp add codex-memory")?;
            }

            // Pin MCP to `direct` mode so each agent keeps its own local entry even when
            // Magpie's MCP router is enabled (keeps startup latency minimal and preserves
            // direct MCP visibility for status/takeover checks).
            let _ = Command::new(&opts.magpie_bin)
                .args(["library", "mcp", "router", "codex-memory", "direct"])
                .output();

            // Magpie does NOT support user-level Skills for `claude-desktop` (only MCP!).
            // Exclude `claude-desktop` from skill target list so fresh installs never abort.
            let skill_agents: Vec<&str> = target_agents_list
                .iter()
                .map(String::as_str)
                .filter(|a| !a.eq_ignore_ascii_case("claude-desktop"))
                .collect();

            if !skill_agents.is_empty() {
                let skill_agents_csv = skill_agents.join(",");
                // Trigger Magpie discovery of newly placed skill directory (retry once if fresh HOME
                // needs a second library pass before recognizing the new folder).
                run_cmd_checked(&opts.magpie_bin, &["library", "sync"], "magpie library sync (index)")?;
                let first_assign = Command::new(&opts.magpie_bin)
                    .args([
                        "library",
                        "skill",
                        "agents",
                        "codex-memory",
                        &skill_agents_csv,
                    ])
                    .output()
                    .map_err(|e| format!("magpie skill agents failed: {e}"))?;
                if !first_assign.status.success() {
                    // Fresh HOME retry: trigger `magpie library` listing + second `sync`, then retry assign
                    let _ = Command::new(&opts.magpie_bin).args(["library"]).output();
                    run_cmd_checked(&opts.magpie_bin, &["library", "sync"], "magpie library sync (retry)")?;
                    run_cmd_checked(
                        &opts.magpie_bin,
                        &[
                            "library",
                            "skill",
                            "agents",
                            "codex-memory",
                            &skill_agents_csv,
                        ],
                        "magpie library skill agents (retry)",
                    )?;
                }
                run_cmd_checked(&opts.magpie_bin, &["library", "sync"], "magpie library sync (final)")?;
            } else {
                run_cmd_checked(&opts.magpie_bin, &["library", "sync"], "magpie library sync")?;
            }

            // Re-verify MCP actually registered!
            let verify = Command::new(&opts.magpie_bin)
                .args(["library", "mcp", "show", "codex-memory"])
                .output()
                .map_err(|e| format!("magpie verify failed: {e}"))?;
            if !verify.status.success() {
                return Err(format!(
                    "Magpie verification failed after add: {}",
                    String::from_utf8_lossy(&verify.stderr).trim()
                ));
            }

            magpie_registered = true;
            actions.push(format!(
                "registered codex-memory MCP (--local) and Skill via Magpie for [{target_agents_norm}]"
            ));
        }
    }

    // 3. Take over Hermes native memory ONLY when replacement MCP is verified present!
    for cfg_path in discover_hermes_configs(&opts.home_dir) {
        let key = cfg_path.display().to_string();
        let raw = match fs::read_to_string(&cfg_path) {
            Ok(s) => s,
            Err(err) => {
                return Err(format!("unable to read Hermes config '{}': {err}", cfg_path.display()));
            }
        };
        let is_profile = cfg_path != root_hermes_cfg;

        // Completely skip isolated empty-MCP profiles (detected before Magpie ran!)
        if is_profile
            && (isolated_hermes_profiles.contains(&cfg_path) || hermes_has_empty_mcp_servers(&raw))
        {
            actions.push(format!(
                "skipped isolated empty-MCP Hermes profile {}",
                cfg_path.display()
            ));
            continue;
        }

        // For root Hermes config, refuse to disable native memory unless `codex-memory` MCP is actually present!
        if !is_profile && !opts.dry_run && !hermes_has_codex_memory_mcp(&raw) {
            warnings.push(format!(
                "skipped Hermes native memory takeover in {}: codex-memory MCP entry is not present",
                cfg_path.display()
            ));
            continue;
        }

        let (mut updated, mut prev, mut yaml_changed) = takeover_hermes_yaml(&raw);

        if is_profile {
            let (with_mcp, mcp_changed) =
                upsert_hermes_profile_mcp(&updated, &invoke_bin, &forwarded_flags)?;
            if mcp_changed {
                updated = with_mcp;
                prev.added_mcp_entry = true;
                yaml_changed = true;
            }
            if !opts.dry_run && !hermes_has_codex_memory_mcp(&updated) {
                warnings.push(format!(
                    "skipped Hermes profile takeover in {}: no non-empty mcp_servers block to register codex-memory",
                    cfg_path.display()
                ));
                continue;
            }
        }

        // Record skill symlink plan for active profiles
        let mut link_to_create: Option<PathBuf> = None;
        if is_profile {
            if let Some(profile_dir) = cfg_path.parent() {
                let skills_dir = profile_dir.join("skills");
                let skill_link = skills_dir.join("codex-memory");
                if skills_dir.is_dir()
                    && magpie_skill_dir.is_dir()
                    && fs::symlink_metadata(&skill_link).is_err()
                {
                    link_to_create = Some(skill_link);
                }
            }
        }

        if yaml_changed || link_to_create.is_some() {
            // Merge into backup & persist BEFORE mutating!
            let entry = backup.hermes_configs.entry(key.clone()).or_insert_with(|| prev.clone());
            entry.added_mcp_entry |= prev.added_mcp_entry;
            if let Some(ref sl) = link_to_create {
                entry.added_skill_link = Some(sl.display().to_string());
                entry.added_skill_target = Some(magpie_skill_dir.display().to_string());
            }
            persist_checkpoint(&backup)?;

            if yaml_changed {
                if opts.dry_run {
                    actions.push(format!(
                        "[dry-run] take over Hermes memory in {}",
                        cfg_path.display()
                    ));
                } else {
                    atomic_write_preserving_perms(&cfg_path, &updated, 0o600)?;
                    actions.push(format!(
                        "took over Hermes native memory in {}",
                        cfg_path.display()
                    ));
                }
            }
            if let Some(sl) = link_to_create {
                if opts.dry_run {
                    actions.push(format!(
                        "[dry-run] symlink {} -> {}",
                        sl.display(),
                        magpie_skill_dir.display()
                    ));
                } else {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&magpie_skill_dir, &sl)
                        .map_err(|e| format!("profile skill symlink failed: {e}"))?;
                    actions.push(format!(
                        "linked Hermes profile skill {} -> {}",
                        sl.display(),
                        magpie_skill_dir.display()
                    ));
                }
            }
        } else {
            actions.push(format!("Hermes config already aligned in {}", cfg_path.display()));
        }
    }

    // 4. Take over Claude Code (~/.claude/settings.json): create if Claude Code is installed (`~/.claude.json` or `~/.claude/`)
    let claude_dir = opts.home_dir.join(".claude");
    let claude_json = opts.home_dir.join(".claude.json");
    let claude_settings_path = claude_dir.join("settings.json");
    let claude_detected = claude_settings_path.is_file() || claude_json.is_file() || claude_dir.is_dir();

    if claude_detected {
        let claude_has_mcp = opts.dry_run || claude_json_has_codex_memory_mcp(&claude_json);
        if !claude_has_mcp {
            warnings.push(format!(
                "skipped Claude Code memory takeover: codex-memory MCP not found in {}",
                claude_json.display()
            ));
        } else {
            let file_existed = claude_settings_path.is_file();
            let raw = if file_existed {
                fs::read_to_string(&claude_settings_path).map_err(|e| e.to_string())?
            } else {
                "{}".to_string()
            };
            let hook_cmd = build_hook_command(&invoke_bin, &forwarded_flags, "claude-hook");
            let (updated, prev_backup, changed) =
                takeover_claude_settings(&raw, &claude_settings_path, file_existed, &hook_cmd)?;

            if changed {
                if backup.claude_settings.is_none() {
                    backup.claude_settings = Some(prev_backup);
                } else if let Some(ref mut existing_bk) = backup.claude_settings {
                    existing_bk.installed_hook_command = hook_cmd.clone();
                }
                persist_checkpoint(&backup)?;

                if opts.dry_run {
                    actions.push(format!(
                        "[dry-run] set autoMemoryEnabled=false + SessionStart hook in {}",
                        claude_settings_path.display()
                    ));
                } else {
                    atomic_write_preserving_perms(&claude_settings_path, &updated, 0o600)?;
                    actions.push(format!(
                        "took over Claude Code memory (autoMemoryEnabled=false + SessionStart hook) in {}",
                        claude_settings_path.display()
                    ));
                }
            } else {
                actions.push(format!(
                    "Claude Code memory takeover & SessionStart hook already active in {}",
                    claude_settings_path.display()
                ));
            }
        }
    }

    // 5. Antigravity & Antigravity CLI (~/.gemini/config/hooks.json): merge ONLY our SessionStart handler
    let gemini_config_dir = opts.home_dir.join(".gemini").join("config");
    if gemini_config_dir.is_dir() {
        let hooks_path = gemini_config_dir.join("hooks.json");
        let existed = hooks_path.is_file();
        let raw = if existed {
            fs::read_to_string(&hooks_path).map_err(|e| e.to_string())?
        } else {
            "{}".to_string()
        };
        let hook_cmd = build_hook_command(&invoke_bin, &forwarded_flags, "antigravity-hook");
        let (updated, prev_bk, changed) =
            takeover_antigravity_hooks(&raw, &hooks_path, existed, &hook_cmd)?;

        if changed {
            if backup.antigravity_hooks.is_none() {
                backup.antigravity_hooks = Some(prev_bk);
            } else if let Some(ref mut existing_bk) = backup.antigravity_hooks {
                existing_bk.installed_hook_command = hook_cmd.clone();
            }
            persist_checkpoint(&backup)?;

            if opts.dry_run {
                actions.push(format!(
                    "[dry-run] install Antigravity SessionStart hook in {}",
                    hooks_path.display()
                ));
            } else {
                atomic_write_preserving_perms(&hooks_path, &updated, 0o644)?;
                actions.push(format!(
                    "installed Antigravity SessionStart hook in {}",
                    hooks_path.display()
                ));
            }
        } else {
            actions.push(format!(
                "Antigravity SessionStart hook already active in {}",
                hooks_path.display()
            ));
        }
    }

    Ok(InstallReport {
        dry_run: opts.dry_run,
        binary_link: invoke_bin,
        magpie_registered,
        actions,
        warnings,
    })
}

/// Cleanly reverses every takeover change and unregisters from Magpie Library.
/// Retains `takeover_backup.json` and returns `Err` if ANY rollback step fails so retries are always safe.
pub fn run_uninstall(opts: &InstallOptions) -> Result<InstallReport, String> {
    validate_cache_outside_codex(opts)?;

    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    let Some(mut backup) = load_backup_strict(&opts.cache_dir)? else {
        return Err(format!(
            "no rollback backup found at {}; refusing to guess prior settings",
            backup_path(&opts.cache_dir).display()
        ));
    };

    // 1. Restore Hermes configs & verify skill symlink ownership before removing
    let hermes_keys: Vec<String> = backup.hermes_configs.keys().cloned().collect();
    for path_str in hermes_keys {
        let prev = backup.hermes_configs.get(&path_str).cloned().unwrap();
        let p = PathBuf::from(&path_str);
        let mut step_ok = true;

        if p.is_file() {
            match fs::read_to_string(&p) {
                Ok(raw) => {
                    let mut restored = restore_hermes_yaml(&raw, &prev);
                    if prev.added_mcp_entry {
                        restored = remove_hermes_profile_mcp(&restored);
                    }
                    if opts.dry_run {
                        actions.push(format!("[dry-run] restore Hermes config {path_str}"));
                    } else if let Err(e) = atomic_write_preserving_perms(&p, &restored, 0o600) {
                        errors.push(format!("restore {path_str}: {e}"));
                        step_ok = false;
                    } else {
                        actions.push(format!("restored Hermes native memory in {path_str}"));
                    }
                }
                Err(e) => {
                    errors.push(format!("read {path_str} during uninstall: {e}"));
                    step_ok = false;
                }
            }
        } else {
            warnings.push(format!("Hermes config {path_str} no longer exists; skipped"));
        }

        if let Some(ref skill_link) = prev.added_skill_link {
            let sp = PathBuf::from(skill_link);
            if let Ok(meta) = fs::symlink_metadata(&sp) {
                if meta.file_type().is_symlink() {
                    let target_matches = match (&prev.added_skill_target, fs::read_link(&sp).ok()) {
                        (Some(expected), Some(actual)) => actual == Path::new(expected),
                        (None, Some(actual)) => actual.ends_with("codex-memory"),
                        _ => false,
                    };
                    if target_matches {
                        if opts.dry_run {
                            actions.push(format!("[dry-run] remove profile skill link {skill_link}"));
                        } else if let Err(e) = fs::remove_file(&sp) {
                            errors.push(format!("remove symlink {skill_link}: {e}"));
                            step_ok = false;
                        } else {
                            actions.push(format!("removed Hermes profile skill link {skill_link}"));
                        }
                    } else {
                        warnings.push(format!(
                            "skipped removing {skill_link}: symlink target changed since install"
                        ));
                    }
                } else {
                    warnings.push(format!(
                        "skipped removing {skill_link}: path is no longer a symlink"
                    ));
                }
            }
        }

        if step_ok && !opts.dry_run {
            backup.hermes_configs.remove(&path_str);
            let _ = save_backup(&opts.cache_dir, &backup);
        }
    }

    // 2. Restore Claude Code settings.json (preserving sibling hooks!)
    if let Some(claude_bk) = backup.claude_settings.clone() {
        let p = PathBuf::from(&claude_bk.path);
        if p.is_file() {
            match fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|raw| restore_claude_settings(&raw, &claude_bk))
            {
                Ok((restored, remove_file)) => {
                    if opts.dry_run {
                        actions.push(format!("[dry-run] restore Claude Code settings {}", p.display()));
                    } else if remove_file {
                        match fs::remove_file(&p) {
                            Ok(()) => {
                                actions.push(format!("removed newly created {}", p.display()));
                                backup.claude_settings = None;
                                let _ = save_backup(&opts.cache_dir, &backup);
                            }
                            Err(e) => errors.push(format!("remove {}: {e}", p.display())),
                        }
                    } else {
                        match atomic_write_preserving_perms(&p, &restored, 0o600) {
                            Ok(()) => {
                                actions.push(format!(
                                    "restored Claude Code memory & removed bridge hook in {}",
                                    p.display()
                                ));
                                backup.claude_settings = None;
                                let _ = save_backup(&opts.cache_dir, &backup);
                            }
                            Err(e) => errors.push(format!("restore {}: {e}", p.display())),
                        }
                    }
                }
                Err(e) => errors.push(format!("restore Claude settings: {e}")),
            }
        } else {
            backup.claude_settings = None;
            if !opts.dry_run {
                let _ = save_backup(&opts.cache_dir, &backup);
            }
        }
    }

    // 3. Restore Antigravity hooks.json (preserving sibling events & hooks!)
    if let Some(agy_bk) = backup.antigravity_hooks.clone() {
        let p = PathBuf::from(&agy_bk.path);
        if p.is_file() {
            match fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|raw| restore_antigravity_hooks(&raw, &agy_bk))
            {
                Ok((restored, remove_file)) => {
                    if opts.dry_run {
                        actions.push(format!("[dry-run] restore Antigravity hooks {}", p.display()));
                    } else if remove_file {
                        match fs::remove_file(&p) {
                            Ok(()) => {
                                actions.push(format!("removed newly created {}", p.display()));
                                backup.antigravity_hooks = None;
                                let _ = save_backup(&opts.cache_dir, &backup);
                            }
                            Err(e) => errors.push(format!("remove {}: {e}", p.display())),
                        }
                    } else {
                        match atomic_write_preserving_perms(&p, &restored, 0o644) {
                            Ok(()) => {
                                actions.push(format!("removed bridge hook from {}", p.display()));
                                backup.antigravity_hooks = None;
                                let _ = save_backup(&opts.cache_dir, &backup);
                            }
                            Err(e) => errors.push(format!("restore {}: {e}", p.display())),
                        }
                    }
                }
                Err(e) => errors.push(format!("restore Antigravity hooks: {e}")),
            }
        } else {
            backup.antigravity_hooks = None;
            if !opts.dry_run {
                let _ = save_backup(&opts.cache_dir, &backup);
            }
        }
    }

    // 4. Unregister from Magpie Library (re-verify ownership & treat already-absent as done!)
    let mut magpie_still_active = backup.magpie_mcp_created || backup.magpie_skill_created;
    if !opts.skip_magpie && magpie_still_active {
        if !opts.magpie_bin.is_file() {
            errors.push(format!(
                "Magpie binary not found at {}; cannot unregister codex-memory from Magpie",
                opts.magpie_bin.display()
            ));
        } else if opts.dry_run {
            actions.push("[dry-run] remove codex-memory MCP & disable Skill in Magpie".to_string());
        } else {
            if backup.magpie_mcp_created {
                let show_out = Command::new(&opts.magpie_bin)
                    .args(["library", "mcp", "show", "codex-memory"])
                    .output()
                    .map_err(|e| format!("magpie mcp show failed: {e}"))?;
                if show_out.status.success() {
                    let stdout = String::from_utf8_lossy(&show_out.stdout);
                    let is_ours = serde_json::from_str::<Value>(&stdout)
                        .ok()
                        .and_then(|v| v.get("command").and_then(Value::as_str).map(|c| c.contains("codex-memory-bridge")))
                        .unwrap_or(false);
                    if is_ours {
                        match run_cmd_checked(
                            &opts.magpie_bin,
                            &["library", "mcp", "rm", "codex-memory"],
                            "magpie library mcp rm codex-memory",
                        ) {
                            Ok(()) => {
                                backup.magpie_mcp_created = false;
                                let _ = save_backup(&opts.cache_dir, &backup);
                                actions.push("removed codex-memory MCP from Magpie Library".into());
                            }
                            Err(e) => errors.push(e),
                        }
                    } else {
                        warnings.push("skipped removing Magpie MCP 'codex-memory': command was replaced by a non-bridge server".into());
                        backup.magpie_mcp_created = false;
                        let _ = save_backup(&opts.cache_dir, &backup);
                    }
                } else {
                    // Already absent (idempotent retry!)
                    let stderr = String::from_utf8_lossy(&show_out.stderr);
                    if stderr.contains("no server called") || stderr.contains("not found") {
                        backup.magpie_mcp_created = false;
                        let _ = save_backup(&opts.cache_dir, &backup);
                    } else {
                        errors.push(format!("magpie mcp show failed: {}", stderr.trim()));
                    }
                }
            }
            if backup.magpie_skill_created {
                let skill_out = Command::new(&opts.magpie_bin)
                    .args(["library", "skill", "agents", "codex-memory", "none"])
                    .output()
                    .map_err(|e| format!("magpie skill agents failed: {e}"))?;
                let stderr = String::from_utf8_lossy(&skill_out.stderr);
                if skill_out.status.success() || stderr.contains("no skill called") {
                    backup.magpie_skill_created = false;
                    let _ = save_backup(&opts.cache_dir, &backup);
                    actions.push("disabled codex-memory Skill in Magpie Library".into());
                } else {
                    errors.push(format!("magpie library skill agents none failed: {}", stderr.trim()));
                }
            }
            if let Err(e) = run_cmd_checked(&opts.magpie_bin, &["library", "sync"], "magpie library sync") {
                errors.push(e);
            }
        }
        magpie_still_active = backup.magpie_mcp_created || backup.magpie_skill_created;
    } else if opts.skip_magpie && magpie_still_active {
        warnings.push(
            "Magpie entries remain registered because --skip-magpie was passed; retaining binary symlink and rollback backup for a full uninstall".into(),
        );
    }

    // 5. Remove installed binary symlink/copy ONLY if created by us AND Magpie no longer depends on it
    if !magpie_still_active {
        if let Some(link_str) = backup.binary_link_created.clone() {
            let lp = PathBuf::from(&link_str);
            if let Ok(meta) = fs::symlink_metadata(&lp) {
                #[cfg(unix)]
                let removable = meta.file_type().is_symlink();
                #[cfg(windows)]
                let removable = meta.is_file() || meta.file_type().is_symlink();
                if removable {
                    if opts.dry_run {
                        actions.push(format!("[dry-run] remove installed binary {link_str}"));
                    } else if let Err(e) = fs::remove_file(&lp) {
                        errors.push(format!("remove {link_str}: {e}"));
                    } else {
                        backup.binary_link_created = None;
                        let _ = save_backup(&opts.cache_dir, &backup);
                        actions.push(format!("removed installed binary {link_str}"));
                    }
                }
            } else {
                backup.binary_link_created = None;
            }
        }
    }

    if !errors.is_empty() {
        return Err(format!(
            "uninstall incomplete (rollback backup preserved at {}): {}",
            backup_path(&opts.cache_dir).display(),
            errors.join("; ")
        ));
    }

    if !opts.dry_run && !magpie_still_active {
        let _ = fs::remove_file(backup_path(&opts.cache_dir));
    }

    Ok(InstallReport {
        dry_run: opts.dry_run,
        binary_link: opts
            .home_dir
            .join(".local")
            .join("bin")
            .join(BINARY_NAME)
            .display()
            .to_string(),
        magpie_registered: false,
        actions,
        warnings,
    })
}

fn run_cmd_checked(bin: &Path, args: &[&str], label: &str) -> Result<(), String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("{label}: spawn failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("{label} failed (exit {:?}): {detail}", out.status.code()));
    }
    Ok(())
}

pub fn collect_status(backend: &LocalMemoriesBackend, home_dir: &Path) -> StatusReport {
    let memories_root = backend.root();
    let summary_exists = memories_root.join("memory_summary.md").is_file();
    let skysight_count = fs::read_dir(memories_root.join("extensions/skysight/resources"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".md"))
                .count()
        })
        .unwrap_or(0);
    let pending = backend
        .list_pending_notes(200)
        .map(|r| {
            r.notes
                .iter()
                .filter(|n| n.status != "unconfirmed_older")
                .count()
        })
        .unwrap_or(0);

    let bin_link = home_dir.join(".local").join("bin").join(BINARY_NAME);
    let bin_ok = bin_link.is_file();

    let mut agents = Vec::new();

    // Antigravity
    let agy_mcp = home_dir.join(".gemini/config/mcp_config.json");
    let agy_hooks = home_dir.join(".gemini/config/hooks.json");
    agents.push(AgentStatus {
        agent: "antigravity".into(),
        config_path: agy_mcp.display().to_string(),
        detected: home_dir.join(".gemini/config").is_dir(),
        mcp_registered: file_contains(&agy_mcp, "codex-memory"),
        native_memory_taken_over: true,
        startup_hook_installed: file_contains(&agy_hooks, HOOK_SUBCMD_MARKER),
        notes: "MCP + Skill via Magpie; SessionStart hook in ~/.gemini/config/hooks.json".into(),
    });

    // Claude Code
    let cc_mcp = home_dir.join(".claude.json");
    let cc_settings = home_dir.join(".claude/settings.json");
    let cc_auto_off = fs::read_to_string(&cc_settings)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("autoMemoryEnabled").and_then(Value::as_bool))
        .map(|b| !b)
        .unwrap_or(false);
    agents.push(AgentStatus {
        agent: "claude".into(),
        config_path: cc_settings.display().to_string(),
        detected: cc_settings.is_file() || cc_mcp.is_file(),
        mcp_registered: file_contains(&cc_mcp, "codex-memory"),
        native_memory_taken_over: cc_auto_off,
        startup_hook_installed: file_contains(&cc_settings, HOOK_SUBCMD_MARKER),
        notes: "autoMemoryEnabled=false + SessionStart hook + MCP & Skill via Magpie".into(),
    });

    // Claude Desktop
    #[cfg(windows)]
    let cd_cfg = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir.join("AppData").join("Roaming"))
        .join("Claude")
        .join("claude_desktop_config.json");
    #[cfg(not(windows))]
    let cd_cfg = home_dir.join("Library/Application Support/Claude/claude_desktop_config.json");
    agents.push(AgentStatus {
        agent: "claude-desktop".into(),
        config_path: cd_cfg.display().to_string(),
        detected: cd_cfg.is_file(),
        mcp_registered: file_contains(&cd_cfg, "codex-memory"),
        native_memory_taken_over: true,
        startup_hook_installed: false,
        notes: "MCP via Magpie (Desktop app has no local SessionStart command hook)".into(),
    });

    // Cursor (optional, reported when detected)
    let cursor_cfg = home_dir.join(".cursor").join("mcp.json");
    if cursor_cfg.is_file() {
        agents.push(AgentStatus {
            agent: "cursor".into(),
            config_path: cursor_cfg.display().to_string(),
            detected: true,
            mcp_registered: file_contains(&cursor_cfg, "codex-memory"),
            native_memory_taken_over: true,
            startup_hook_installed: false,
            notes: "MCP + Skill via Magpie".into(),
        });
    }

    // Hermes (root + profiles)
    let root_h = home_dir.join(".hermes/config.yaml");
    for h_cfg in discover_hermes_configs(home_dir) {
        let raw = fs::read_to_string(&h_cfg).unwrap_or_default();
        let is_isolated = h_cfg != root_h && hermes_has_empty_mcp_servers(&raw);
        let (_, current, _) = takeover_hermes_yaml(&raw);
        let disabled = current.memory_enabled.as_deref() == Some("false")
            && current.user_profile_enabled.as_deref() == Some("false");
        let label = if h_cfg == root_h {
            "hermes (default)".to_string()
        } else {
            let pname = h_cfg
                .parent()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "profile".into());
            format!("hermes ({pname})")
        };
        agents.push(AgentStatus {
            agent: label,
            config_path: h_cfg.display().to_string(),
            detected: true,
            mcp_registered: hermes_has_codex_memory_mcp(&raw),
            native_memory_taken_over: disabled,
            startup_hook_installed: false,
            notes: if is_isolated {
                "Isolated profile (mcp_servers: {}); intentionally left untouched".into()
            } else {
                "Native MEMORY.md/USER.md disabled; MCP + Skill active".into()
            },
        });
    }

    // DeepSeek Harness
    let dsh_cfg = home_dir.join(".dsh/profiles/web/cordis.patch.yml");
    agents.push(AgentStatus {
        agent: "dsh".into(),
        config_path: dsh_cfg.display().to_string(),
        detected: dsh_cfg.is_file(),
        mcp_registered: file_contains(&dsh_cfg, "codex-memory"),
        native_memory_taken_over: true,
        startup_hook_installed: false,
        notes: "MCP + Skill via Magpie (no conflicting local auto-memory)".into(),
    });

    // Codex (must remain UNTOUCHED!)
    let codex_cfg = backend.config.codex_home.join("config.toml");
    let codex_clean = !file_contains(&codex_cfg, "codex-memory");
    agents.push(AgentStatus {
        agent: "codex (source of truth)".into(),
        config_path: codex_cfg.display().to_string(),
        detected: codex_cfg.is_file(),
        mcp_registered: !codex_clean,
        native_memory_taken_over: false,
        startup_hook_installed: false,
        notes: if codex_clean {
            "OK: untouched native owner of ~/.codex/memories/".into()
        } else {
            "WARNING: codex-memory reference found in Codex config.toml!".into()
        },
    });

    StatusReport {
        memories_root: memories_root.display().to_string(),
        memories_root_exists: memories_root.is_dir(),
        memory_summary_exists: summary_exists,
        skysight_summary_count: skysight_count,
        pending_ad_hoc_notes: pending,
        binary_link_ok: bin_ok,
        backup_exists: backup_path(&backend.config.cache_dir).is_file(),
        agents,
    }
}

fn claude_json_has_codex_memory_mcp(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    doc.get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.get("codex-memory"))
        .and_then(Value::as_object)
        .and_then(|entry| entry.get("command").and_then(Value::as_str))
        .is_some_and(|cmd| !cmd.trim().is_empty())
}

fn file_contains(path: &Path, needle: &str) -> bool {
    fs::read_to_string(path)
        .map(|s| s.contains(needle))
        .unwrap_or(false)
}

fn discover_hermes_configs(home_dir: &Path) -> Vec<PathBuf> {
    let mut configs = Vec::new();
    let root_cfg = home_dir.join(".hermes/config.yaml");
    if root_cfg.is_file() {
        configs.push(root_cfg);
    }
    let profiles_dir = home_dir.join(".hermes/profiles");
    if let Ok(rd) = fs::read_dir(profiles_dir) {
        let mut profile_paths: Vec<PathBuf> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    return None;
                }
                let cfg = e.path().join("config.yaml");
                cfg.is_file().then_some(cfg)
            })
            .collect();
        profile_paths.sort();
        configs.extend(profile_paths);
    }
    configs
}

// ============================================================================
// Surgical, indent-aware, comment-preserving YAML & JSON editors
// ============================================================================

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => {
                if idx == 0 || line.as_bytes()[idx - 1].is_ascii_whitespace() {
                    return &line[..idx];
                }
            }
            _ => {}
        }
    }
    line
}

fn is_top_level_yaml_key(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    let cleaned = strip_yaml_comment(line).trim();
    if cleaned.is_empty() {
        return None;
    }
    let (k, rest) = cleaned.split_once(':')?;
    Some((k.trim(), rest.trim()))
}

pub fn hermes_has_empty_mcp_servers(raw: &str) -> bool {
    for line in raw.lines() {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            if k == "mcp_servers" && rest == "{}" {
                return true;
            }
        }
    }
    false
}

pub fn hermes_has_codex_memory_mcp(raw: &str) -> bool {
    let mut in_mcp = false;
    let mut child_indent: Option<usize> = None;
    for line in raw.lines() {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            in_mcp = k == "mcp_servers" && rest.is_empty();
            child_indent = None;
            continue;
        }
        if !in_mcp {
            continue;
        }
        let cleaned = strip_yaml_comment(line);
        let trimmed = cleaned.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let expected = *child_indent.get_or_insert(indent);
        if indent == expected && trimmed.starts_with("codex-memory:") {
            return true;
        }
    }
    false
}

/// Disables `memory_enabled`, `user_profile_enabled`, and sets `nudge_interval: 0` as direct
/// children of top-level `memory:` in Hermes YAML — handling:
/// - missing `memory:` section (appends cleanly);
/// - partial `memory:` section missing some keys (inserts missing direct keys);
/// - inline flow `memory: {...}` (expands cleanly and preserves original line in backup);
/// - ignores deeper nested keys of the same name.
pub fn takeover_hermes_yaml(raw: &str) -> (String, HermesMemoryBackup, bool) {
    let lines: Vec<&str> = raw.lines().collect();
    let mut mem_start: Option<usize> = None;
    let mut mem_end: usize = lines.len();
    let mut inline_flow: Option<String> = None;

    for (idx, line) in lines.iter().enumerate() {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            if mem_start.is_some() {
                mem_end = idx;
                break;
            }
            if k == "memory" {
                mem_start = Some(idx);
                if !rest.is_empty() {
                    inline_flow = Some((*line).to_string());
                }
            }
        }
    }

    let mut prev = HermesMemoryBackup::default();
    let Some(start) = mem_start else {
        // No `memory:` section at all -> Hermes defaults to memory_enabled=true! Append explicit block.
        let mut out = raw.to_string();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("memory:\n  memory_enabled: false\n  user_profile_enabled: false\n  nudge_interval: 0\n");
        return (out, prev, true);
    };

    prev.had_memory_section = true;

    // Inline or multi-line flow like `memory: {}` or `memory: {\n  memory_enabled: true,\n  memory_char_limit: 9137\n}`
    if let Some(first_line) = inline_flow {
        let mut flow_end = start;
        let mut depth: i32 = 0;
        let mut saw_open = false;
        for (idx, line) in lines.iter().enumerate().skip(start) {
            let cleaned = strip_yaml_comment(line);
            for ch in cleaned.chars() {
                if ch == '{' {
                    depth += 1;
                    saw_open = true;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            flow_end = idx;
            if saw_open && depth <= 0 {
                break;
            }
            if !saw_open {
                break;
            }
        }
        let full_flow = lines[start..=flow_end].join("\n");
        prev.had_inline_memory_flow = Some(full_flow.clone());

        // Preserve any non-takeover keys inside the flow mapping (e.g. `memory_char_limit: 9137`)
        let extra_entries = extract_flow_extra_entries(&full_flow);
        let mut out = Vec::with_capacity(lines.len() + 4 + extra_entries.len());
        out.extend(lines[..start].iter().map(|s| (*s).to_string()));
        out.push("memory:".to_string());
        out.push("  memory_enabled: false".to_string());
        out.push("  user_profile_enabled: false".to_string());
        out.push("  nudge_interval: 0".to_string());
        for (k, v) in extra_entries {
            out.push(format!("  {k}: {v}"));
        }
        let _ = first_line;
        out.extend(lines[flow_end + 1..].iter().map(|s| (*s).to_string()));
        let mut result = out.join("\n");
        if raw.ends_with('\n') {
            result.push('\n');
        }
        return (result, prev, true);
    }

    // Detect direct child indentation inside `memory:` block
    let mut direct_indent: Option<usize> = None;
    for line in &lines[start + 1..mem_end] {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - trimmed.len();
        if ind > 0 {
            direct_indent = Some(direct_indent.map_or(ind, |cur| cur.min(ind)));
        }
    }
    let child_indent_len = direct_indent.unwrap_or(2);
    let child_indent = " ".repeat(child_indent_len);

    let mut changed = false;
    let mut saw_mem = false;
    let mut saw_prof = false;
    let mut saw_nudge = false;

    let mut out = Vec::with_capacity(lines.len() + 3);
    out.extend(lines[..=start].iter().map(|s| (*s).to_string()));

    for line in &lines[start + 1..mem_end] {
        let indent_len = line.len() - line.trim_start().len();
        if indent_len == child_indent_len {
            if let Some((new_line, old_val, did_change)) =
                rewrite_yaml_kv(line, "memory_enabled", "false")
            {
                prev.memory_enabled = Some(old_val);
                saw_mem = true;
                changed |= did_change;
                out.push(new_line);
                continue;
            }
            if let Some((new_line, old_val, did_change)) =
                rewrite_yaml_kv(line, "user_profile_enabled", "false")
            {
                prev.user_profile_enabled = Some(old_val);
                saw_prof = true;
                changed |= did_change;
                out.push(new_line);
                continue;
            }
            if let Some((new_line, old_val, did_change)) =
                rewrite_yaml_kv(line, "nudge_interval", "0")
            {
                prev.nudge_interval = Some(old_val);
                saw_nudge = true;
                changed |= did_change;
                out.push(new_line);
                continue;
            }
        }
        out.push((*line).to_string());
    }

    // Insert any missing direct keys so Hermes defaults cannot stay active!
    if !saw_mem {
        out.push(format!("{child_indent}memory_enabled: false"));
        changed = true;
    }
    if !saw_prof {
        out.push(format!("{child_indent}user_profile_enabled: false"));
        changed = true;
    }
    if !saw_nudge {
        out.push(format!("{child_indent}nudge_interval: 0"));
        changed = true;
    }

    out.extend(lines[mem_end..].iter().map(|s| (*s).to_string()));
    let mut result = out.join("\n");
    if raw.ends_with('\n') {
        result.push('\n');
    }
    (result, prev, changed)
}

pub fn restore_hermes_yaml(raw: &str, prev: &HermesMemoryBackup) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let mut mem_start: Option<usize> = None;
    let mut mem_end: usize = lines.len();

    for (idx, line) in lines.iter().enumerate() {
        if let Some((k, _)) = is_top_level_yaml_key(line) {
            if mem_start.is_some() {
                mem_end = idx;
                break;
            }
            if k == "memory" {
                mem_start = Some(idx);
            }
        }
    }

    let Some(start) = mem_start else {
        return raw.to_string();
    };

    if !prev.had_memory_section {
        // Entire `memory:` section was appended by us -> remove it cleanly.
        let mut out = Vec::with_capacity(lines.len());
        out.extend(lines[..start].iter().copied());
        out.extend(lines[mem_end..].iter().copied());
        let mut res = out.join("\n");
        if raw.ends_with('\n') && !res.is_empty() {
            res.push('\n');
        }
        return res;
    }

    if let Some(ref orig_flow) = prev.had_inline_memory_flow {
        let mut out = Vec::with_capacity(lines.len());
        out.extend(lines[..start].iter().map(|s| (*s).to_string()));
        out.push(orig_flow.clone());
        out.extend(lines[mem_end..].iter().map(|s| (*s).to_string()));
        let mut res = out.join("\n");
        if raw.ends_with('\n') {
            res.push('\n');
        }
        return res;
    }

    let mut direct_indent: Option<usize> = None;
    for line in &lines[start + 1..mem_end] {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - trimmed.len();
        if ind > 0 {
            direct_indent = Some(direct_indent.map_or(ind, |cur| cur.min(ind)));
        }
    }
    let child_indent_len = direct_indent.unwrap_or(2);

    let mut out = Vec::with_capacity(lines.len());
    out.extend(lines[..=start].iter().map(|s| (*s).to_string()));

    for line in &lines[start + 1..mem_end] {
        let indent_len = line.len() - line.trim_start().len();
        if indent_len == child_indent_len {
            if let Some((rebuilt, _, _)) = rewrite_yaml_kv(line, "memory_enabled", "placeholder") {
                let _ = rebuilt;
                match &prev.memory_enabled {
                    Some(v) => {
                        if let Some((r, _, _)) = rewrite_yaml_kv(line, "memory_enabled", v) {
                            out.push(r);
                        }
                    }
                    None => {} // Key was absent originally -> remove inserted line
                }
                continue;
            }
            if rewrite_yaml_kv(line, "user_profile_enabled", "placeholder").is_some() {
                if let Some(ref v) = prev.user_profile_enabled {
                    if let Some((r, _, _)) = rewrite_yaml_kv(line, "user_profile_enabled", v) {
                        out.push(r);
                    }
                }
                continue;
            }
            if rewrite_yaml_kv(line, "nudge_interval", "placeholder").is_some() {
                if let Some(ref v) = prev.nudge_interval {
                    if let Some((r, _, _)) = rewrite_yaml_kv(line, "nudge_interval", v) {
                        out.push(r);
                    }
                }
                continue;
            }
        }
        out.push((*line).to_string());
    }

    out.extend(lines[mem_end..].iter().map(|s| (*s).to_string()));
    let mut result = out.join("\n");
    if raw.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn rewrite_yaml_kv(line: &str, key: &str, new_val: &str) -> Option<(String, String, bool)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return None;
    }
    let indent_len = line.len() - trimmed.len();
    if indent_len == 0 {
        return None;
    }
    let prefix = format!("{key}:");
    let after_key = trimmed.strip_prefix(&prefix)?;
    let (val_part, comment_part) = match after_key.find('#') {
        Some(idx) => (&after_key[..idx], Some(&after_key[idx..])),
        None => (after_key, None),
    };
    let old_val = val_part.trim().to_string();
    let indent = &line[..indent_len];
    let rebuilt = match comment_part {
        Some(comment) => format!("{indent}{key}: {new_val} {comment}"),
        None => format!("{indent}{key}: {new_val}"),
    };
    Some((rebuilt, old_val.clone(), old_val != new_val))
}

fn extract_flow_extra_entries(flow_block: &str) -> Vec<(String, String)> {
    let Some(open) = flow_block.find('{') else {
        return Vec::new();
    };
    let Some(close) = flow_block.rfind('}') else {
        return Vec::new();
    };
    if close <= open {
        return Vec::new();
    }
    let inner = &flow_block[open + 1..close];
    let mut extras = Vec::new();
    for part in inner.split(',') {
        let p = strip_yaml_comment(part).trim();
        if p.is_empty() {
            continue;
        }
        if let Some((k, v)) = p.split_once(':') {
            let key = k.trim().trim_matches('"').trim_matches('\'');
            let val = v.trim();
            if !key.is_empty()
                && !matches!(
                    key,
                    "memory_enabled" | "user_profile_enabled" | "nudge_interval"
                )
            {
                extras.push((key.to_string(), val.to_string()));
            }
        }
    }
    extras
}

/// Inserts OR updates `codex-memory:` inside a non-empty top-level `mcp_servers:` YAML block
/// (handling `mcp_servers: # comment`, 2- or 4-space indentation, and updating forwarded flags
/// on reinstall if existing entry belongs to `codex-memory-bridge`).
pub fn upsert_hermes_profile_mcp(
    raw: &str,
    invoke_bin: &str,
    forwarded_flags: &[String],
) -> Result<(String, bool), String> {
    if hermes_has_codex_memory_mcp(raw) {
        // Verify existing entry belongs to codex-memory-bridge before replacing
        let existing_block = extract_hermes_codex_memory_block(raw);
        if !existing_block.contains("codex-memory-bridge") {
            return Err("refusing to overwrite foreign 'codex-memory' entry in Hermes profile mcp_servers".into());
        }
        let stripped = remove_hermes_profile_mcp(raw);
        let (rebuilt, _) = inject_hermes_profile_mcp(&stripped, invoke_bin, forwarded_flags);
        let changed = rebuilt != raw;
        return Ok((rebuilt, changed));
    }
    Ok(inject_hermes_profile_mcp(raw, invoke_bin, forwarded_flags))
}

fn extract_hermes_codex_memory_block(raw: &str) -> String {
    let mut in_mcp = false;
    let mut entry_indent: Option<usize> = None;
    let mut buf = Vec::new();
    for line in raw.lines() {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            in_mcp = k == "mcp_servers" && rest.is_empty();
            entry_indent = None;
            continue;
        }
        if in_mcp {
            let trimmed = line.trim_start();
            let ind = line.len() - trimmed.len();
            if let Some(ei) = entry_indent {
                if trimmed.is_empty() || ind > ei {
                    buf.push(line);
                    continue;
                }
                break;
            }
            if ind > 0 && strip_yaml_comment(line).trim_start().starts_with("codex-memory:") {
                entry_indent = Some(ind);
                buf.push(line);
            }
        }
    }
    buf.join("\n")
}

/// Injects `codex-memory:` into a non-empty top-level `mcp_servers:` YAML block (handling
/// `mcp_servers: # comment` and detecting actual child indentation such as 2 or 4 spaces!).
pub fn inject_hermes_profile_mcp(
    raw: &str,
    invoke_bin: &str,
    forwarded_flags: &[String],
) -> (String, bool) {
    let lines: Vec<&str> = raw.lines().collect();
    let mut mcp_start: Option<usize> = None;
    let mut mcp_end: usize = lines.len();

    for (idx, line) in lines.iter().enumerate() {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            if mcp_start.is_some() {
                mcp_end = idx;
                break;
            }
            if k == "mcp_servers" && rest.is_empty() {
                mcp_start = Some(idx);
            }
        }
    }

    let Some(start) = mcp_start else {
        return (raw.to_string(), false);
    };

    // Detect actual direct-child indentation inside `mcp_servers:`
    let mut child_indent_len: Option<usize> = None;
    for line in &lines[start + 1..mcp_end] {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - trimmed.len();
        if ind > 0 {
            child_indent_len = Some(child_indent_len.map_or(ind, |cur| cur.min(ind)));
        }
    }
    let ci = child_indent_len.unwrap_or(2);
    let step = ci;
    let i1 = " ".repeat(ci);
    let i2 = " ".repeat(ci + step);
    let i3 = " ".repeat(ci + step * 2);

    // Already present?
    for line in &lines[start + 1..mcp_end] {
        let ind = line.len() - line.trim_start().len();
        if ind == ci && strip_yaml_comment(line).trim_start().starts_with("codex-memory:") {
            return (raw.to_string(), false);
        }
    }

    let mut out = Vec::with_capacity(lines.len() + 6 + forwarded_flags.len());
    out.extend(lines[..mcp_end].iter().map(|s| (*s).to_string()));
    out.push(format!("{i1}codex-memory:"));
    out.push(format!(
        "{i2}command: {}",
        serde_json::to_string(invoke_bin).unwrap_or_else(|_| format!("\"{invoke_bin}\""))
    ));
    out.push(format!("{i2}args:"));
    for flag in forwarded_flags {
        out.push(format!(
            "{i3}- {}",
            serde_json::to_string(flag).unwrap_or_else(|_| format!("\"{flag}\""))
        ));
    }
    out.push(format!("{i3}- mcp"));
    out.extend(lines[mcp_end..].iter().map(|s| (*s).to_string()));

    let mut result = out.join("\n");
    if raw.ends_with('\n') {
        result.push('\n');
    }
    (result, true)
}

/// Removes only the `codex-memory:` entry inside top-level `mcp_servers:`, regardless of indentation.
pub fn remove_hermes_profile_mcp(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let mut in_mcp = false;
    let mut entry_indent: Option<usize> = None;
    let mut out = Vec::with_capacity(lines.len());

    for line in lines {
        if let Some((k, rest)) = is_top_level_yaml_key(line) {
            in_mcp = k == "mcp_servers" && rest.is_empty();
            entry_indent = None;
            out.push(line);
            continue;
        }
        if in_mcp {
            let trimmed = line.trim_start();
            let ind = line.len() - trimmed.len();
            if let Some(ei) = entry_indent {
                if trimmed.is_empty() || ind > ei {
                    continue;
                }
                entry_indent = None;
            }
            if ind > 0 && strip_yaml_comment(line).trim_start().starts_with("codex-memory:") {
                entry_indent = Some(ind);
                continue;
            }
        }
        out.push(line);
    }

    let mut result = out.join("\n");
    if raw.ends_with('\n') {
        result.push('\n');
    }
    result
}

pub fn takeover_claude_settings(
    raw: &str,
    path: &Path,
    file_existed: bool,
    hook_cmd: &str,
) -> Result<(String, ClaudeSettingsBackup, bool), String> {
    let mut doc: Value = serde_json::from_str(raw)
        .map_err(|e| format!("parse {}: {e}", path.display()))?;
    let obj = doc
        .as_object_mut()
        .ok_or_else(|| format!("{} must be a JSON object", path.display()))?;

    let mut backup = ClaudeSettingsBackup {
        path: path.display().to_string(),
        file_existed,
        had_auto_memory_enabled: obj.contains_key("autoMemoryEnabled"),
        prev_auto_memory_enabled: obj.get("autoMemoryEnabled").cloned(),
        installed_hook_command: hook_cmd.to_string(),
        replaced_prev_command: None,
    };

    let mut changed = false;
    if obj.get("autoMemoryEnabled").and_then(Value::as_bool) != Some(false) {
        obj.insert("autoMemoryEnabled".into(), Value::Bool(false));
        changed = true;
    }

    let hooks_obj = obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("Claude settings 'hooks' field is not a JSON object")?;

    let session_start = hooks_obj
        .entry("SessionStart")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or("Claude settings 'hooks.SessionStart' is not an array")?;

    let mut found = false;
    for group in session_start.iter_mut() {
        if let Some(arr) = group.get_mut("hooks").and_then(Value::as_array_mut) {
            for h in arr.iter_mut() {
                if is_bridge_hook_handler(h) {
                    found = true;
                    let old_cmd = h.get("command").and_then(Value::as_str).unwrap_or("");
                    if old_cmd != hook_cmd {
                        backup.replaced_prev_command = Some(old_cmd.to_string());
                        h["command"] = Value::String(hook_cmd.to_string());
                        changed = true;
                    }
                }
            }
        }
    }
    if !found {
        session_start.push(json!({
            "hooks": [
                {
                    "type": "command",
                    "command": hook_cmd,
                    "timeout": 5
                }
            ]
        }));
        changed = true;
    }

    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok((rendered, backup, changed))
}

/// Restores `autoMemoryEnabled` and removes/restores ONLY our exact handler inside
/// `hooks.SessionStart` — never deleting sibling handlers or matchers in the same group!
pub fn restore_claude_settings(
    raw: &str,
    backup: &ClaudeSettingsBackup,
) -> Result<(String, bool), String> {
    let mut doc: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let obj = doc.as_object_mut().ok_or("settings.json must be an object")?;

    if backup.had_auto_memory_enabled {
        if let Some(ref prev) = backup.prev_auto_memory_enabled {
            obj.insert("autoMemoryEnabled".into(), prev.clone());
        }
    } else {
        obj.remove("autoMemoryEnabled");
    }

    let mut remove_hooks_key = false;
    if let Some(hooks_obj) = obj.get_mut("hooks").and_then(Value::as_object_mut) {
        let mut remove_ss = false;
        if let Some(arr) = hooks_obj.get_mut("SessionStart").and_then(Value::as_array_mut) {
            for group in arr.iter_mut() {
                if let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                    if let Some(ref prev_cmd) = backup.replaced_prev_command {
                        for h in handlers.iter_mut() {
                            if handler_matches_installed(h, &backup.installed_hook_command) {
                                h["command"] = Value::String(prev_cmd.clone());
                            }
                        }
                    } else {
                        handlers.retain(|h| !handler_matches_installed(h, &backup.installed_hook_command));
                    }
                }
            }
            // Drop a group ONLY if its own `hooks` array is now empty.
            arr.retain(|group| {
                group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .map_or(true, |hs| !hs.is_empty())
            });
            remove_ss = arr.is_empty();
        }
        if remove_ss {
            hooks_obj.remove("SessionStart");
        }
        remove_hooks_key = hooks_obj.is_empty();
    }
    if remove_hooks_key {
        obj.remove("hooks");
    }

    let remove_file = !backup.file_existed && obj.is_empty();
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok((rendered, remove_file))
}

/// Merges ONLY our `SessionStart` handler inside `"codex-memory.SessionStart"` in Antigravity's
/// `~/.gemini/config/hooks.json`, preserving any existing `enabled`, `PreToolUse`, `Stop`, or sibling
/// `SessionStart` handlers!
pub fn takeover_antigravity_hooks(
    raw: &str,
    path: &Path,
    file_existed: bool,
    hook_cmd: &str,
) -> Result<(String, AntigravityHooksBackup, bool), String> {
    let mut doc: Value = if raw.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(raw).map_err(|e| format!("parse {}: {e}", path.display()))?
    };
    let obj = doc.as_object_mut().ok_or("hooks.json must be a JSON object")?;
    let group_existed = obj.contains_key("codex-memory");

    let mut backup = AntigravityHooksBackup {
        path: path.display().to_string(),
        file_existed,
        group_existed,
        installed_hook_command: hook_cmd.to_string(),
        replaced_prev_command: None,
    };

    let group_obj = obj
        .entry("codex-memory")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("hooks.json 'codex-memory' entry is not a JSON object")?;

    let ss_arr = group_obj
        .entry("SessionStart")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or("hooks.json 'codex-memory.SessionStart' is not an array")?;

    let mut changed = false;
    let mut found = false;
    for h in ss_arr.iter_mut() {
        if is_bridge_hook_handler(h) {
            found = true;
            let old_cmd = h.get("command").and_then(Value::as_str).unwrap_or("");
            if old_cmd != hook_cmd {
                backup.replaced_prev_command = Some(old_cmd.to_string());
                h["command"] = Value::String(hook_cmd.to_string());
                changed = true;
            }
        }
    }
    if !found {
        ss_arr.push(json!({
            "type": "command",
            "command": hook_cmd,
            "timeout": 5
        }));
        changed = true;
    }

    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok((rendered, backup, changed))
}

pub fn restore_antigravity_hooks(
    raw: &str,
    backup: &AntigravityHooksBackup,
) -> Result<(String, bool), String> {
    let mut doc: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let obj = doc.as_object_mut().ok_or("hooks.json must be a JSON object")?;

    let mut remove_group = false;
    if let Some(group_obj) = obj.get_mut("codex-memory").and_then(Value::as_object_mut) {
        let mut remove_ss = false;
        if let Some(ss_arr) = group_obj.get_mut("SessionStart").and_then(Value::as_array_mut) {
            if let Some(ref prev_cmd) = backup.replaced_prev_command {
                for h in ss_arr.iter_mut() {
                    if handler_matches_installed(h, &backup.installed_hook_command) {
                        h["command"] = Value::String(prev_cmd.clone());
                    }
                }
            } else {
                ss_arr.retain(|h| !handler_matches_installed(h, &backup.installed_hook_command));
            }
            remove_ss = ss_arr.is_empty();
        }
        if remove_ss {
            group_obj.remove("SessionStart");
        }
        remove_group = !backup.group_existed && group_obj.is_empty();
    }
    if remove_group {
        obj.remove("codex-memory");
    }

    let remove_file = !backup.file_existed && obj.is_empty();
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok((rendered, remove_file))
}

fn is_bridge_hook_handler(h: &Value) -> bool {
    h.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.contains(HOOK_COMMAND_MARKER) && c.contains(HOOK_SUBCMD_MARKER))
}

fn handler_matches_installed(h: &Value, installed_cmd: &str) -> bool {
    match h.get("command").and_then(Value::as_str) {
        Some(c) if !installed_cmd.is_empty() && c == installed_cmd => true,
        Some(c) => c.contains(HOOK_COMMAND_MARKER) && c.contains(HOOK_SUBCMD_MARKER),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_agents_rejects_codex() {
        assert!(validate_target_agents("antigravity,codex,hermes").is_err());
        assert!(validate_target_agents("codex@wsl:Ubuntu").is_err());
        assert!(validate_target_agents("agy,antigravity,claude,hermes").is_ok());
    }

    #[test]
    fn test_shell_quote_handles_spaces() {
        let cmd = build_hook_command(
            "/Users/My User/.local/bin/codex-memory-bridge",
            &["--read-only".into()],
            "claude-hook",
        );
        #[cfg(windows)]
        assert_eq!(
            cmd,
            "\"/Users/My User/.local/bin/codex-memory-bridge\" --read-only prompt-inject --format claude-hook"
        );
        #[cfg(not(windows))]
        assert_eq!(
            cmd,
            "'/Users/My User/.local/bin/codex-memory-bridge' --read-only prompt-inject --format claude-hook"
        );
    }

    #[test]
    fn test_hermes_yaml_partial_missing_and_flow_roundtrip() {
        // 1. Standard block with comments
        let orig = "model:\n  provider: magpie\nmemory:\n  # comment\n  memory_enabled: true\n  user_profile_enabled: true\n  nudge_interval: 10 # every 10 turns\ndisplay:\n  compact: false\n";
        let (taken, bk, changed) = takeover_hermes_yaml(orig);
        assert!(changed);
        assert_eq!(restore_hermes_yaml(&taken, &bk), orig);

        // 2. Partial memory block (only memory_enabled present -> missing keys inserted & removed on restore)
        let partial = "memory:\n  memory_enabled: true\nother: 1\n";
        let (taken_p, bk_p, ch_p) = takeover_hermes_yaml(partial);
        assert!(ch_p);
        assert!(taken_p.contains("  user_profile_enabled: false"));
        assert!(taken_p.contains("  nudge_interval: 0"));
        assert_eq!(restore_hermes_yaml(&taken_p, &bk_p), partial);

        // 3. Missing memory section completely -> appended & cleanly removed on restore
        let no_mem = "model:\n  provider: magpie\n";
        let (taken_n, bk_n, ch_n) = takeover_hermes_yaml(no_mem);
        assert!(ch_n);
        assert!(taken_n.contains("memory:\n  memory_enabled: false"));
        assert_eq!(restore_hermes_yaml(&taken_n, &bk_n), no_mem);

        // 5. Multi-line flow `memory: {\n  memory_enabled: true,\n  memory_char_limit: 9137\n}`
        let multiline_flow = "mcp_servers:\n  codex-memory:\n    command: /bin/x\nmemory: {\n  memory_enabled: true,\n  memory_char_limit: 9137\n}\n";
        let (taken_mf, bk_mf, ch_mf) = takeover_hermes_yaml(multiline_flow);
        assert!(ch_mf);
        assert!(!taken_mf.contains('}'), "must not leave dangling closing brace: {taken_mf}");
        assert!(taken_mf.contains("  memory_enabled: false"));
        assert!(taken_mf.contains("  memory_char_limit: 9137"));
        assert_eq!(restore_hermes_yaml(&taken_mf, &bk_mf), multiline_flow);
    }

    #[test]
    fn test_hermes_profile_mcp_4space_and_comment_and_empty() {
        let orig = "mcp_servers: # active servers\n    blender:\n        command: /bin/blender\nproviders:\n    magpie: {}\n";
        let (injected, added) = inject_hermes_profile_mcp(orig, "/bin/bridge", &["--read-only".into()]);
        assert!(added);
        assert!(injected.contains("    codex-memory:\n        command: \"/bin/bridge\"\n        args:\n            - \"--read-only\"\n            - mcp\n"));
        assert!(hermes_has_codex_memory_mcp(&injected));
        assert_eq!(remove_hermes_profile_mcp(&injected), orig);

        let isolated = "memory:\n  memory_enabled: false\nmcp_servers: {}\n";
        assert!(hermes_has_empty_mcp_servers(isolated));
    }

    #[test]
    fn test_claude_restore_preserves_sibling_hook_in_same_group() {
        let orig = r#"{
  "model": "opus",
  "hooks": {
    "SessionStart": [
      {
        "matcher": "startup",
        "hooks": [
          { "type": "command", "command": "/usr/local/bin/user-hook" },
          { "type": "command", "command": "/old/codex-memory-bridge prompt-inject --format claude-hook" }
        ]
      }
    ]
  }
}"#;
        let p = PathBuf::from("/tmp/settings.json");
        let (taken, bk, changed) =
            takeover_claude_settings(orig, &p, true, "/new/codex-memory-bridge prompt-inject --format claude-hook").unwrap();
        assert!(changed);
        let (restored, remove_file) = restore_claude_settings(&taken, &bk).unwrap();
        assert!(!remove_file);
        assert!(restored.contains("/usr/local/bin/user-hook"));
        assert!(restored.contains("startup"));
        assert!(restored.contains("/old/codex-memory-bridge prompt-inject --format claude-hook"));
    }

    #[test]
    fn test_antigravity_hooks_preserves_other_events_in_codex_memory_group() {
        let orig = r#"{"codex-memory":{"enabled":false,"PreToolUse":[{"matcher":"*","hooks":[{"command":"echo hi"}]}]}}"#;
        let p = PathBuf::from("/tmp/hooks.json");
        let (taken, bk, changed) =
            takeover_antigravity_hooks(orig, &p, true, "/bin/codex-memory-bridge prompt-inject --format antigravity-hook").unwrap();
        assert!(changed);
        let v: Value = serde_json::from_str(&taken).unwrap();
        assert_eq!(v["codex-memory"]["enabled"], false);
        assert!(v["codex-memory"]["PreToolUse"].is_array());
        assert_eq!(v["codex-memory"]["SessionStart"].as_array().unwrap().len(), 1);

        let (restored, remove_file) = restore_antigravity_hooks(&taken, &bk).unwrap();
        assert!(!remove_file);
        let vr: Value = serde_json::from_str(&restored).unwrap();
        assert_eq!(vr["codex-memory"]["enabled"], false);
        assert!(vr["codex-memory"]["PreToolUse"].is_array());
        assert!(vr["codex-memory"].get("SessionStart").is_none());
    }
}
