// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use std::process::ExitCode;

use codex_memory_bridge::backend::{BackendConfig, LocalMemoriesBackend, default_codex_home};
use codex_memory_bridge::mcp;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_usage() {
    eprintln!(
        "Usage: codex-memory-bridge <COMMAND>\n\nCommands:\n  mcp        Run the JSON-RPC 2.0 MCP server over stdio\n  status     Show detected Codex memory directory availability\n  --version  Print version\n  --help     Print help"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--version"] | ["-V"] => {
            println!("codex-memory-bridge {VERSION}");
            ExitCode::SUCCESS
        }
        ["--help"] | ["-h"] => {
            print_usage();
            ExitCode::SUCCESS
        }
        ["mcp"] => {
            let backend =
                LocalMemoriesBackend::new(BackendConfig::from_codex_home(default_codex_home()));
            match mcp::run_stdio_server(backend) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ["status"] => {
            let backend =
                LocalMemoriesBackend::new(BackendConfig::from_codex_home(default_codex_home()));
            let root = backend.root();
            let report = serde_json::json!({
                "memories_root": root,
                "memories_root_exists": root.is_dir(),
                "memory_summary_exists": root.join("memory_summary.md").is_file(),
            });
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            ExitCode::SUCCESS
        }
        _ => {
            print_usage();
            ExitCode::from(2)
        }
    }
}
