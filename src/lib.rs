// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

pub mod activity;
pub mod backend;
pub mod error;
pub mod mcp;
pub mod path;
pub mod prompt;
pub mod redact;

// Constants aligned with `openai/codex` `codex-rs/ext/memories/src/lib.rs`
pub const DEFAULT_LIST_MAX_RESULTS: usize = 2_000;
pub const MAX_LIST_RESULTS: usize = 2_000;
pub const DEFAULT_SEARCH_MAX_RESULTS: usize = 200;
pub const MAX_SEARCH_RESULTS: usize = 200;
pub const DEFAULT_READ_MAX_TOKENS: usize = 20_000;
pub const SUMMARY_TOKEN_LIMIT: usize = 2_500;
pub const DEFAULT_SEARCH_MAX_CHARS: usize = 12_000;
pub const DEFAULT_ACTIVITY_MAX_CHARS: usize = 12_000;
