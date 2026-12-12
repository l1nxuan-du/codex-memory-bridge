// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use serde_json::Value;
use std::process::Command;

#[test]
fn manifest_delegates_distribution_to_host() {
    let plugin: Value =
        serde_json::from_str(include_str!("../.claude-plugin/plugin.json")).unwrap();
    let servers: Value = serde_json::from_str(include_str!("../.mcp.json")).unwrap();
    assert_eq!(plugin["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(plugin["mcpServers"], "./.mcp.json");
    assert_eq!(plugin["skills"], "./skills/");
    assert!(plugin.get("agents").is_none());
    assert!(plugin.get("hooks").is_none());
    assert_eq!(
        servers["mcpServers"][plugin["name"].as_str().unwrap()],
        serde_json::json!({"command":"node", "args":["${CLAUDE_PLUGIN_ROOT}/scripts/mcp.mjs"]})
    );
    assert!(std::path::Path::new("scripts/mcp.mjs").is_file());
}

#[test]
fn cli_leaves_host_configuration_alone() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codex-memory-bridge"))
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("CODEX_HOME", home.path().join(".codex"))
            .env("XDG_CACHE_HOME", home.path().join(".cache"))
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["install"][..],
        &["uninstall"],
        &["--agents", "all"],
        &["mcp", "--read-only"],
        &["mcp", "--exclude-skysight"],
        &["mcp", "--codex-home", "."],
        &["--memories-root", "."],
        &["--cache-dir", "."],
        &["--no-redact"],
    ] {
        assert_eq!(run(args).status.code(), Some(2));
    }
    let result = run(&["status"]);
    assert!(result.status.success());
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["memories_root_exists"], false);
    assert!(status.get("agents").is_none());
    assert_eq!(home.path().read_dir().unwrap().count(), 0);
}
