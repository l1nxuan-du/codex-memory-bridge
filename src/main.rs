// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use codex_memory_bridge::activity::{ActivityGranularity, ActivitySection, RecentActivityRequest};
use codex_memory_bridge::backend::{
    AddAdHocMemoryNoteRequest, BackendConfig, ListMemoriesRequest, LocalMemoriesBackend,
    ReadMemoryRequest, SearchMatchMode, SearchMemoriesRequest, default_codex_home,
};
use codex_memory_bridge::prompt::{PromptInjectFormat, format_prompt_inject};
use codex_memory_bridge::{
    DEFAULT_ACTIVITY_MAX_CHARS, DEFAULT_LIST_MAX_RESULTS, DEFAULT_READ_MAX_TOKENS,
    DEFAULT_SEARCH_MAX_CHARS, DEFAULT_SEARCH_MAX_RESULTS, mcp,
};

#[derive(Parser, Debug)]
#[command(
    name = "codex-memory-bridge",
    version,
    about = "Rust MCP server & CLI bridging Codex native memories and Chronicle/Skysight activity summaries to other AI agents."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the JSON-RPC 2.0 MCP server over stdio
    Mcp,

    /// Render Codex-isomorphic startup memory prompt for SessionStart hooks or CLI injection
    PromptInject {
        #[arg(long, value_enum, default_value_t = CliPromptFormat::Plain)]
        format: CliPromptFormat,
    },

    /// Show the detected memory directory and summary availability
    Status,

    /// Read memory_summary.md plus any pending ad-hoc notes
    Summary {
        #[arg(long, default_value_t = false)]
        no_pending: bool,
    },

    /// Read Chronicle/Skysight desktop activity summaries
    Activity {
        #[arg(long, default_value_t = 24)]
        hours_back: u32,
        #[arg(long, value_enum, default_value_t = CliGranularity::Auto)]
        granularity: CliGranularity,
        #[arg(long, value_enum, default_value_t = CliSection::MemorySummary)]
        section: CliSection,
        #[arg(long)]
        app: Option<String>,
        #[arg(long, default_value_t = 12)]
        limit: usize,
        #[arg(long, default_value_t = DEFAULT_ACTIVITY_MAX_CHARS)]
        max_chars: usize,
    },

    /// List entries inside the Codex memories store
    List {
        path: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = DEFAULT_LIST_MAX_RESULTS)]
        max_results: usize,
    },

    /// Read a memory file by relative path
    Read {
        path: String,
        #[arg(long, default_value_t = 1)]
        line_offset: usize,
        #[arg(long)]
        max_lines: Option<usize>,
    },

    /// Search Codex memory files
    Search {
        #[arg(required = true)]
        queries: Vec<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 1)]
        context_lines: usize,
        #[arg(long, default_value_t = false)]
        case_sensitive: bool,
        #[arg(long, default_value_t = false)]
        normalized: bool,
        #[arg(long)]
        within_lines: Option<usize>,
        #[arg(long, default_value_t = false)]
        all_same_line: bool,
        #[arg(long, default_value_t = DEFAULT_SEARCH_MAX_RESULTS)]
        max_results: usize,
        #[arg(long, default_value_t = DEFAULT_SEARCH_MAX_CHARS)]
        max_chars: usize,
    },

    /// Append an immutable ad-hoc memory note into extensions/ad_hoc/notes/
    AddNote {
        #[arg(long)]
        note: String,
        #[arg(long)]
        filename: Option<String>,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        source_agent: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        supersedes: Option<String>,
    },

    /// List ad-hoc notes and their conservative consolidation status
    Pending {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliPromptFormat {
    Plain,
    ClaudeHook,
    AntigravityHook,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliGranularity {
    Auto,
    #[value(name = "6h")]
    SixHour,
    #[value(name = "10min")]
    TenMin,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliSection {
    Overview,
    MemorySummary,
    UserContext,
    Full,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let backend = LocalMemoriesBackend::new(BackendConfig::from_codex_home(default_codex_home()));

    let res: Result<(), String> = match cli.command {
        Command::Mcp => mcp::run_stdio_server(backend).map_err(|e| e.to_string()),
        Command::PromptInject { format } => {
            let fmt = match format {
                CliPromptFormat::Plain => PromptInjectFormat::Plain,
                CliPromptFormat::ClaudeHook => PromptInjectFormat::ClaudeHook,
                CliPromptFormat::AntigravityHook => PromptInjectFormat::AntigravityHook,
            };
            format_prompt_inject(&backend, fmt)
                .map(|s| println!("{s}"))
                .map_err(|e| e.to_string())
        }
        Command::Status => {
            let root = backend.root();
            let report = serde_json::json!({
                "memories_root": root,
                "memories_root_exists": root.is_dir(),
                "memory_summary_exists": root.join("memory_summary.md").is_file(),
            });
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            Ok(())
        }
        Command::Summary { no_pending } => backend
            .get_summary(!no_pending)
            .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
            .map_err(|e| e.to_string()),
        Command::Activity {
            hours_back,
            granularity,
            section,
            app,
            limit,
            max_chars,
        } => {
            let granularity = match granularity {
                CliGranularity::Auto => ActivityGranularity::Auto,
                CliGranularity::SixHour => ActivityGranularity::SixHour,
                CliGranularity::TenMin => ActivityGranularity::TenMin,
            };
            let section = match section {
                CliSection::Overview => ActivitySection::Overview,
                CliSection::MemorySummary => ActivitySection::MemorySummary,
                CliSection::UserContext => ActivitySection::UserContext,
                CliSection::Full => ActivitySection::Full,
            };
            backend
                .recent_activity(RecentActivityRequest {
                    hours_back,
                    granularity,
                    section,
                    app_filter: app,
                    limit,
                    max_chars,
                })
                .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
                .map_err(|e| e.to_string())
        }
        Command::List {
            path,
            cursor,
            max_results,
        } => backend
            .list(ListMemoriesRequest {
                path,
                cursor,
                max_results,
            })
            .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
            .map_err(|e| e.to_string()),
        Command::Read {
            path,
            line_offset,
            max_lines,
        } => backend
            .read(ReadMemoryRequest {
                path,
                line_offset,
                max_lines,
                max_tokens: DEFAULT_READ_MAX_TOKENS,
            })
            .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
            .map_err(|e| e.to_string()),
        Command::Search {
            queries,
            path,
            context_lines,
            case_sensitive,
            normalized,
            within_lines,
            all_same_line,
            max_results,
            max_chars,
        } => {
            let match_mode = if let Some(line_count) = within_lines {
                SearchMatchMode::AllWithinLines { line_count }
            } else if all_same_line {
                SearchMatchMode::AllOnSameLine
            } else {
                SearchMatchMode::Any
            };
            backend
                .search(SearchMemoriesRequest {
                    queries,
                    match_mode,
                    path,
                    cursor: None,
                    context_lines,
                    case_sensitive,
                    normalized,
                    max_results,
                    max_chars: Some(max_chars),
                })
                .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
                .map_err(|e| e.to_string())
        }
        Command::AddNote {
            note,
            filename,
            slug,
            source_agent,
            category,
            supersedes,
        } => backend
            .add_ad_hoc_note(AddAdHocMemoryNoteRequest {
                filename,
                slug,
                note,
                source_agent,
                category,
                supersedes,
                force_duplicate: false,
            })
            .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
            .map_err(|e| e.to_string()),
        Command::Pending { limit } => backend
            .list_pending_notes(limit)
            .map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
            .map_err(|e| e.to_string()),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
