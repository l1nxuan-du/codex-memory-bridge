use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use codex_memory_bridge::activity::{ActivityGranularity, ActivitySection, RecentActivityRequest};
use codex_memory_bridge::backend::{
    AddAdHocMemoryNoteRequest, BackendConfig, ListMemoriesRequest, LocalMemoriesBackend,
    ReadMemoryRequest, SearchMatchMode, SearchMemoriesRequest, default_cache_dir,
    default_codex_home, detect_memories_root, user_home_dir,
};
use codex_memory_bridge::install::{
    DEFAULT_TARGET_AGENTS, InstallOptions, collect_status, default_magpie_bin, run_install,
    run_uninstall,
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
    about = "Lossless Rust MCP server & CLI bridging Codex native memories and Chronicle/Skysight activity summaries to other AI agents."
)]
struct Cli {
    /// Override CODEX_HOME (defaults to $CODEX_HOME or ~/.codex)
    #[arg(long, env = "CODEX_HOME", global = true)]
    codex_home: Option<PathBuf>,

    /// Override memories root directory directly (defaults to config.toml version or <codex_home>/memories)
    #[arg(long, global = true)]
    memories_root: Option<PathBuf>,

    /// Override external bridge cache directory (defaults to ~/.cache/codex-memory-bridge)
    #[arg(long, global = true)]
    cache_dir: Option<PathBuf>,

    /// Disable ad-hoc note writing (read-only mode)
    #[arg(long, global = true, default_value_t = false)]
    read_only: bool,

    /// Exclude Chronicle/Skysight desktop activity summaries
    #[arg(long, global = true, default_value_t = false)]
    exclude_skysight: bool,

    /// Disable automatic secret redaction on reads
    #[arg(long, global = true, default_value_t = false)]
    no_redact: bool,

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

    /// Install binary link, register MCP + Skill via Magpie, and automatically take over conflicting native agent memory systems
    Install {
        /// Target Magpie agent list (default excludes codex itself)
        #[arg(long, default_value = DEFAULT_TARGET_AGENTS)]
        agents: String,
        /// Path to Magpie CLI binary (auto-detected per OS when omitted)
        #[arg(long)]
        magpie_bin: Option<PathBuf>,
        /// Skip Magpie registration (only run local agent takeover & hooks where MCP already exists)
        #[arg(long, default_value_t = false)]
        skip_magpie: bool,
        /// Preview actions without modifying files
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },

    /// Revert native agent memory takeovers from backup and unregister from Magpie
    Uninstall {
        #[arg(long)]
        magpie_bin: Option<PathBuf>,
        #[arg(long, default_value_t = false)]
        skip_magpie: bool,
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },

    /// Inspect health of ~/.codex/memories/, Magpie registration, and every local agent's takeover status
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

fn default_home_dir() -> PathBuf {
    user_home_dir()
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let codex_home = cli.codex_home.unwrap_or_else(default_codex_home);
    let memories_root = cli
        .memories_root
        .clone()
        .unwrap_or_else(|| detect_memories_root(&codex_home));
    let cache_dir = cli.cache_dir.unwrap_or_else(default_cache_dir);

    let backend = LocalMemoriesBackend::new(BackendConfig {
        codex_home: codex_home.clone(),
        memories_root,
        cache_dir: cache_dir.clone(),
        read_only: cli.read_only,
        exclude_skysight: cli.exclude_skysight,
        redact_on_read: !cli.no_redact,
    });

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
        Command::Install {
            agents,
            magpie_bin,
            skip_magpie,
            dry_run,
        } => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("codex-memory-bridge"));
            let opts = InstallOptions {
                home_dir: default_home_dir(),
                codex_home,
                memories_root_override: cli.memories_root,
                binary_path: exe,
                cache_dir,
                magpie_bin: magpie_bin.unwrap_or_else(default_magpie_bin),
                target_agents: agents,
                read_only: cli.read_only,
                exclude_skysight: cli.exclude_skysight,
                no_redact: cli.no_redact,
                skip_magpie,
                dry_run,
            };
            run_install(&opts).map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
        }
        Command::Uninstall {
            magpie_bin,
            skip_magpie,
            dry_run,
        } => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("codex-memory-bridge"));
            let opts = InstallOptions {
                home_dir: default_home_dir(),
                codex_home,
                memories_root_override: cli.memories_root,
                binary_path: exe,
                cache_dir,
                magpie_bin: magpie_bin.unwrap_or_else(default_magpie_bin),
                target_agents: DEFAULT_TARGET_AGENTS.to_string(),
                read_only: cli.read_only,
                exclude_skysight: cli.exclude_skysight,
                no_redact: cli.no_redact,
                skip_magpie,
                dry_run,
            };
            run_uninstall(&opts).map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap()))
        }
        Command::Status => {
            let report = collect_status(&backend, &default_home_dir());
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
