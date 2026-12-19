// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use crate::error::MemoriesError;
use crate::path::{
    display_relative_path, is_excluded_path, is_hidden_path, metadata_or_none, path_is_inside,
    read_sorted_dir_entries, reject_symlink, resolve_scoped_path, validate_memories_root,
};
use crate::redact::{
    WriteLedger, WriteLedgerEntry, detect_secret, exact_content_hash,
    redact_secrets_preserving_lines,
};
use crate::{
    DEFAULT_READ_MAX_TOKENS, DEFAULT_SEARCH_MAX_CHARS, MAX_LIST_RESULTS, MAX_SEARCH_RESULTS,
    SUMMARY_TOKEN_LIMIT,
};

const AD_HOC_NOTES_DIR: &[&str] = &["extensions", "ad_hoc", "notes"];
const AD_HOC_NOTE_FILENAME_MAX_BYTES: usize = 128;
const AD_HOC_NOTE_SLUG_MAX_BYTES: usize = 80;
const TIMESTAMP_PREFIX_LEN: usize = "YYYY-MM-DDTHH-MM-SS-".len();
/// Conservative clock/phase2-race margin when comparing note mtime against summary mtime.
const CONSOLIDATION_RACE_MARGIN_SECS: u64 = 120;

#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub codex_home: PathBuf,
    pub memories_root: PathBuf,
    pub cache_dir: PathBuf,
}

impl BackendConfig {
    pub fn from_codex_home(codex_home: PathBuf) -> Self {
        let memories_root = detect_memories_root(&codex_home);
        let cache_dir = default_cache_dir();
        Self {
            codex_home,
            memories_root,
            cache_dir,
        }
    }
}

pub fn user_home_dir() -> PathBuf {
    for key in ["HOME", "USERPROFILE"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
        let combined = format!("{drive}{path}");
        if !combined.trim().is_empty() {
            return PathBuf::from(combined);
        }
    }
    PathBuf::from(".")
}

pub fn default_codex_home() -> PathBuf {
    if let Ok(val) = std::env::var("CODEX_HOME") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    user_home_dir().join(".codex")
}

pub fn default_cache_dir() -> PathBuf {
    if let Ok(val) = std::env::var("XDG_CACHE_HOME") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("codex-memory-bridge");
        }
    }
    user_home_dir().join(".cache").join("codex-memory-bridge")
}

/// Selects the active Codex memory directory matching Codex's own `config.toml`:
/// 1. Explicit `[memories] version = "v2" | "v1"` wins.
/// 2. Existing `<codex_home>/memories/` wins for legacy/existing V1 profiles.
/// 3. Existing `<codex_home>/memories_v2/` wins for existing V2 profiles.
/// 4. On fresh profiles (no `memories/` yet) with `[features] memories = true`, default to
///    `memories_v2/` matching Codex >= 0.165 so bridge writes never force Codex back to V1!
pub fn detect_memories_root(codex_home: &Path) -> PathBuf {
    let cfg_path = codex_home.join("config.toml");
    if let Some(ver) = read_configured_memory_version(&cfg_path) {
        return match ver {
            ConfiguredMemoryVersion::V2 => codex_home.join("memories_v2"),
            ConfiguredMemoryVersion::V1 => codex_home.join("memories"),
        };
    }
    let v1 = codex_home.join("memories");
    let v2 = codex_home.join("memories_v2");
    if v1.is_dir() {
        v1
    } else if v2.is_dir() || is_memories_feature_enabled(&cfg_path) {
        v2
    } else {
        v1
    }
}

fn is_memories_feature_enabled(config_toml: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(config_toml) else {
        return false;
    };
    let mut in_root = true;
    let mut in_features = false;
    for line in raw.lines() {
        let cleaned = strip_toml_comment(line).trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.starts_with('[') && cleaned.ends_with(']') {
            in_root = false;
            in_features = cleaned[1..cleaned.len() - 1].trim() == "features";
            continue;
        }
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if ((in_features && key == "memories") || (in_root && key == "features.memories"))
                && val == "true"
            {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfiguredMemoryVersion {
    V1,
    V2,
}

fn read_configured_memory_version(config_toml: &Path) -> Option<ConfiguredMemoryVersion> {
    let raw = std::fs::read_to_string(config_toml).ok()?;
    let mut in_root = true;
    let mut in_memories_table = false;
    for line in raw.lines() {
        // Strip inline TOML comments (outside quotes)
        let cleaned = strip_toml_comment(line).trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.starts_with('[') && cleaned.ends_with(']') {
            in_root = false;
            let section = cleaned[1..cleaned.len() - 1].trim();
            in_memories_table = section == "memories";
            continue;
        }
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            let is_version_key =
                (in_memories_table && key == "version") || (in_root && key == "memories.version");
            if is_version_key {
                if val.eq_ignore_ascii_case("v2") || val == "2" {
                    return Some(ConfiguredMemoryVersion::V2);
                }
                if val.eq_ignore_ascii_case("v1") || val == "1" {
                    return Some(ConfiguredMemoryVersion::V1);
                }
            }
        }
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

#[derive(Debug, Clone)]
pub struct LocalMemoriesBackend {
    pub config: BackendConfig,
}

impl LocalMemoriesBackend {
    pub fn new(config: BackendConfig) -> Self {
        Self { config }
    }

    pub fn root(&self) -> &Path {
        &self.config.memories_root
    }

    fn ensure_cache_outside_codex(&self) -> Result<(), MemoriesError> {
        if path_is_inside(&self.config.cache_dir, &self.config.codex_home)
            || path_is_inside(&self.config.cache_dir, self.root())
        {
            return Err(MemoriesError::WriteRejected(format!(
                "cache_dir '{}' must not reside inside CODEX_HOME or memories_root",
                self.config.cache_dir.display()
            )));
        }
        Ok(())
    }

    /// Exact port of `codex-rs/ext/memories/src/local/list.rs`.
    pub fn list(
        &self,
        request: ListMemoriesRequest,
    ) -> Result<ListMemoriesResponse, MemoriesError> {
        let max_results = request.max_results.clamp(1, MAX_LIST_RESULTS);
        let start = resolve_scoped_path(self.root(), request.path.as_deref())?;
        let start_index = parse_cursor(request.cursor.as_deref())?;

        let Some(metadata) = metadata_or_none(&start)? else {
            return Err(MemoriesError::NotFound {
                path: request.path.unwrap_or_default(),
            });
        };
        reject_symlink(&display_relative_path(self.root(), &start), &metadata)?;

        let mut entries = if metadata.is_file() {
            vec![MemoryEntry {
                path: display_relative_path(self.root(), &start),
                entry_type: MemoryEntryType::File,
            }]
        } else if metadata.is_dir() {
            let mut entries = Vec::new();
            for (path, file_type) in read_sorted_dir_entries(&start)? {
                if is_hidden_path(&path)
                    || file_type.is_symlink()
                    || is_excluded_path(self.root(), &path)
                {
                    continue;
                }
                let entry_type = if file_type.is_dir() {
                    MemoryEntryType::Directory
                } else if file_type.is_file() {
                    MemoryEntryType::File
                } else {
                    continue;
                };
                entries.push(MemoryEntry {
                    path: display_relative_path(self.root(), &path),
                    entry_type,
                });
            }
            entries
        } else {
            Vec::new()
        };

        if start_index > entries.len() {
            return Err(MemoriesError::invalid_cursor(
                start_index.to_string(),
                "exceeds result count",
            ));
        }

        let end_index = start_index.saturating_add(max_results).min(entries.len());
        let next_cursor = (end_index < entries.len()).then(|| end_index.to_string());
        let truncated = next_cursor.is_some();
        Ok(ListMemoriesResponse {
            path: request.path,
            entries: entries.drain(start_index..end_index).collect(),
            next_cursor,
            truncated,
        })
    }

    /// Exact port of `codex-rs/ext/memories/src/local/read.rs`:
    /// - Automatic Issue #57091 fallback applied on the NORMALIZED relative path (`./rollout_summaries/...` works);
    /// - Redacts complete file text BEFORE line/token slicing so partial reads inside PEM blocks never leak secrets;
    /// - Uses Codex-native middle truncation preserving head and tail.
    pub fn read(&self, request: ReadMemoryRequest) -> Result<ReadMemoryResponse, MemoriesError> {
        if request.line_offset == 0 {
            return Err(MemoriesError::InvalidLineOffset);
        }
        if request.max_lines == Some(0) {
            return Err(MemoriesError::InvalidMaxLines);
        }

        let mut path = resolve_scoped_path(self.root(), Some(request.path.as_str()))?;
        let mut normalized_rel = display_relative_path(self.root(), &path);
        let mut metadata = metadata_or_none(&path)?;

        // Issue #57091 fallback on normalized relative path (e.g. `./rollout_summaries/<note>.md`)
        if metadata.is_none()
            && let Some(filename) = normalized_rel.strip_prefix("rollout_summaries/")
            && !filename.contains('/')
            && !filename.starts_with('.')
        {
            let fallback_rel = format!("extensions/ad_hoc/notes/{filename}");
            if let Ok(fallback_path) = resolve_scoped_path(self.root(), Some(fallback_rel.as_str()))
                && let Some(fallback_meta) = metadata_or_none(&fallback_path)?
            {
                normalized_rel = fallback_rel;
                path = fallback_path;
                metadata = Some(fallback_meta);
            }
        }

        let Some(metadata) = metadata else {
            return Err(MemoriesError::NotFound { path: request.path });
        };
        reject_symlink(&normalized_rel, &metadata)?;
        if !metadata.is_file() {
            return Err(MemoriesError::NotFile {
                path: normalized_rel,
            });
        }

        let raw_content = std::fs::read_to_string(&path)?;
        // Redact full file BEFORE line/token slicing (preserving exact line numbers).
        let safe_full = redact_secrets_preserving_lines(&raw_content);

        let start_byte = line_start_byte_offset(&safe_full, request.line_offset)?;
        let end_byte = line_end_byte_offset(&safe_full, start_byte, request.max_lines);
        let content_from_offset = &safe_full[start_byte..end_byte];

        let max_tokens = if request.max_tokens == 0 {
            DEFAULT_READ_MAX_TOKENS
        } else {
            request.max_tokens
        };
        let (truncated_text, token_truncated) =
            truncate_middle_by_tokens(content_from_offset, max_tokens);
        let truncated = end_byte < safe_full.len() || token_truncated;

        Ok(ReadMemoryResponse {
            path: normalized_rel,
            start_line_number: request.line_offset,
            content: truncated_text,
            truncated,
        })
    }

    /// Exact port of `codex-rs/ext/memories/src/local/search.rs`:
    /// - Redacts complete file text BEFORE matching/extracting context lines;
    /// - Enforces `max_chars` budget even on the first match while keeping cursor progressing.
    pub fn search(
        &self,
        request: SearchMemoriesRequest,
    ) -> Result<SearchMemoriesResponse, MemoriesError> {
        let queries = request
            .queries
            .iter()
            .map(|q| q.trim().to_string())
            .collect::<Vec<_>>();
        if queries.is_empty() || queries.iter().any(String::is_empty) {
            return Err(MemoriesError::EmptyQuery);
        }
        if matches!(
            request.match_mode,
            SearchMatchMode::AllWithinLines { line_count: 0 }
        ) {
            return Err(MemoriesError::InvalidMatchWindow);
        }

        let max_results = request.max_results.clamp(1, MAX_SEARCH_RESULTS);
        let max_chars = request.max_chars.unwrap_or(DEFAULT_SEARCH_MAX_CHARS);
        let start = resolve_scoped_path(self.root(), request.path.as_deref())?;
        let start_index = parse_cursor(request.cursor.as_deref())?;

        let Some(metadata) = metadata_or_none(&start)? else {
            return Err(MemoriesError::NotFound {
                path: request.path.unwrap_or_default(),
            });
        };
        reject_symlink(&display_relative_path(self.root(), &start), &metadata)?;

        let matcher = SearchMatcher::new(
            queries.clone(),
            request.match_mode.clone(),
            request.case_sensitive,
            request.normalized,
        )?;

        let mut matches = Vec::new();
        self.search_entries(
            &start,
            &metadata,
            &matcher,
            request.context_lines,
            &mut matches,
        )?;

        matches.sort_by(|l, r| {
            l.path
                .cmp(&r.path)
                .then(l.match_line_number.cmp(&r.match_line_number))
        });

        if start_index > matches.len() {
            return Err(MemoriesError::invalid_cursor(
                start_index.to_string(),
                "exceeds result count",
            ));
        }

        let mut selected = Vec::new();
        let mut total_chars = 0usize;
        let mut content_clipped = false;
        let mut idx = start_index;
        while idx < matches.len() && selected.len() < max_results {
            let mut m = matches[idx].clone();
            let overhead = m.path.len() + 48;
            if max_chars > 0 {
                if selected.is_empty() {
                    if overhead + m.content.len() > max_chars {
                        let budget = max_chars.saturating_sub(overhead).max(64);
                        m.content = truncate_middle_chars_strict(&m.content, budget);
                        content_clipped = true;
                    }
                } else if total_chars + overhead + m.content.len() > max_chars {
                    break;
                }
            }
            total_chars += overhead + m.content.len();
            selected.push(m);
            idx += 1;
            if content_clipped {
                break;
            }
        }

        let next_cursor = (idx < matches.len()).then(|| idx.to_string());
        let truncated = next_cursor.is_some() || content_clipped;

        Ok(SearchMemoriesResponse {
            queries,
            match_mode: request.match_mode,
            path: request.path,
            matches: selected,
            next_cursor,
            truncated,
        })
    }

    fn search_entries(
        &self,
        current: &Path,
        current_metadata: &std::fs::Metadata,
        matcher: &SearchMatcher,
        context_lines: usize,
        matches: &mut Vec<MemorySearchMatch>,
    ) -> Result<(), MemoriesError> {
        if current_metadata.is_file() {
            self.search_file(current, matcher, context_lines, matches)?;
            return Ok(());
        }
        if !current_metadata.is_dir() {
            return Ok(());
        }

        let mut pending = vec![current.to_path_buf()];
        while let Some(dir_path) = pending.pop() {
            for (path, _) in read_sorted_dir_entries(&dir_path)? {
                if is_hidden_path(&path) || is_excluded_path(self.root(), &path) {
                    continue;
                }
                let Some(meta) = metadata_or_none(&path)? else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file() {
                    self.search_file(&path, matcher, context_lines, matches)?;
                }
            }
        }
        Ok(())
    }

    fn search_file(
        &self,
        path: &Path,
        matcher: &SearchMatcher,
        context_lines: usize,
        matches: &mut Vec<MemorySearchMatch>,
    ) -> Result<(), MemoriesError> {
        let raw = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        let content = redact_secrets_preserving_lines(&raw);
        let lines: Vec<&str> = content.lines().collect();
        let line_matches: Vec<Vec<bool>> = lines
            .iter()
            .map(|line| matcher.matched_query_flags(line))
            .collect();

        let root = self.root();
        match &matcher.match_mode {
            SearchMatchMode::Any => {
                for (idx, flags) in line_matches.iter().enumerate() {
                    if flags.iter().any(|&m| m) {
                        matches.push(build_search_match(
                            root,
                            path,
                            &lines,
                            idx,
                            idx,
                            context_lines,
                            matcher.matched_queries(flags),
                        ));
                    }
                }
            }
            SearchMatchMode::AllOnSameLine => {
                for (idx, flags) in line_matches.iter().enumerate() {
                    if flags.iter().all(|&m| m) {
                        matches.push(build_search_match(
                            root,
                            path,
                            &lines,
                            idx,
                            idx,
                            context_lines,
                            matcher.matched_queries(flags),
                        ));
                    }
                }
            }
            SearchMatchMode::AllWithinLines { line_count } => {
                let mut windows = Vec::new();
                for start_index in 0..lines.len() {
                    if !line_matches[start_index].iter().any(|&m| m) {
                        continue;
                    }
                    let last_allowed = start_index
                        .saturating_add(line_count.saturating_sub(1))
                        .min(lines.len().saturating_sub(1));
                    let mut acc = vec![false; matcher.queries.len()];
                    for (end_index, flags) in line_matches
                        .iter()
                        .enumerate()
                        .take(last_allowed + 1)
                        .skip(start_index)
                    {
                        for (i, &m) in flags.iter().enumerate() {
                            acc[i] |= m;
                        }
                        if acc.iter().all(|&m| m) {
                            windows.push((start_index, end_index, acc));
                            break;
                        }
                    }
                }
                for (idx, (s, e, flags)) in windows.iter().enumerate() {
                    let strictly_contains =
                        windows.iter().enumerate().any(|(other_i, (os, oe, _))| {
                            idx != other_i && s <= os && e >= oe && (s != os || e != oe)
                        });
                    if strictly_contains {
                        continue;
                    }
                    matches.push(build_search_match(
                        root,
                        path,
                        &lines,
                        *s,
                        *e,
                        context_lines,
                        matcher.matched_queries(flags),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Exact port of `codex-rs/ext/memories/src/local/ad_hoc_note.rs`:
    /// - Validates all metadata fields and scans the ENTIRE final note (frontmatter + body) for secrets;
    /// - Validates explicit `filename` BEFORE any dedup and always enforces `create_new(true)` on explicit names;
    /// - Deduplicates only auto-named writes using an exact-case/exact-metadata hash.
    pub fn add_ad_hoc_note(
        &self,
        request: AddAdHocMemoryNoteRequest,
    ) -> Result<AddAdHocMemoryNoteResponse, MemoriesError> {
        validate_memories_root(self.root())?;

        // Validate explicit filename upfront before any dedup or disk checks.
        if let Some(ref explicit) = request.filename {
            validate_ad_hoc_filename(explicit)?;
        }

        let trimmed_note = request.note.trim();
        if trimmed_note.is_empty() {
            return Err(MemoriesError::EmptyAdHocNote);
        }

        // Validate metadata fields against control chars / injection.
        let source_agent =
            sanitize_single_line_meta("source_agent", request.source_agent.as_deref())?;
        let category = sanitize_single_line_meta("category", request.category.as_deref())?;
        let supersedes = sanitize_single_line_meta("supersedes", request.supersedes.as_deref())?;

        let final_body = format_ad_hoc_note_body(
            trimmed_note,
            source_agent.as_deref(),
            category.as_deref(),
            supersedes.as_deref(),
        );

        // Scan the COMPLETE rendered note (frontmatter + body) AND metadata before writing anything.
        if let Some(reason) = detect_secret(&final_body) {
            return Err(MemoriesError::WriteRejected(format!(
                "note refused because final payload {reason}"
            )));
        }
        if let Some(ref agent) = source_agent
            && let Some(reason) = detect_secret(agent)
        {
            return Err(MemoriesError::WriteRejected(format!(
                "source_agent refused because it {reason}"
            )));
        }

        // Exact-content + semantic-metadata hash (case-sensitive, includes category & supersedes).
        let hash_input = format!(
            "cat={}\nsup={}\n---\n{}",
            category.as_deref().unwrap_or(""),
            supersedes.as_deref().unwrap_or(""),
            trimmed_note
        );
        let content_hash = exact_content_hash(&hash_input);

        let cache_safe = self.ensure_cache_outside_codex().is_ok();
        let mut ledger = if cache_safe {
            WriteLedger::load(&self.config.cache_dir)
        } else {
            WriteLedger::default()
        };

        // Explicit `filename` must honor Codex's native `create_new(true)` contract (never silently dedup).
        if request.filename.is_none()
            && !request.force_duplicate
            && let Some(dup) = ledger.find_duplicate(&content_hash)
        {
            let notes_dir_check =
                resolve_scoped_path(self.root(), Some("extensions/ad_hoc/notes"))?;
            let existing_path = notes_dir_check.join(&dup.filename);
            if let Some(meta) = metadata_or_none(&existing_path)?
                && !meta.file_type().is_symlink()
                && meta.is_file()
            {
                return Ok(AddAdHocMemoryNoteResponse {
                    filename: dup.filename.clone(),
                    relative_path: format!("extensions/ad_hoc/notes/{}", dup.filename),
                    deduplicated: true,
                });
            }
        }

        let notes_dir = self.ensure_notes_dir()?;

        let (filename, mut file) = match request.filename {
            Some(explicit) => {
                let target = notes_dir.join(&explicit);
                let file = match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                {
                    Ok(f) => f,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(MemoriesError::AdHocNoteAlreadyExists { filename: explicit });
                    }
                    Err(err) => return Err(err.into()),
                };
                (explicit, file)
            }
            None => {
                let base_slug = sanitize_slug(request.slug.as_deref().unwrap_or("note"));
                let ts = Utc::now().format("%Y-%m-%dT%H-%M-%S").to_string();
                let mut chosen = None;
                for attempt in 0u32..50 {
                    let slug = if attempt == 0 {
                        base_slug.clone()
                    } else {
                        let suffix = format!("-{}", attempt + 1);
                        let max_base = AD_HOC_NOTE_SLUG_MAX_BYTES.saturating_sub(suffix.len());
                        let mut cut = base_slug.chars().take(max_base).collect::<String>();
                        while cut.ends_with('-') {
                            cut.pop();
                        }
                        if cut.is_empty() {
                            cut.push_str("note");
                        }
                        format!("{cut}{suffix}")
                    };
                    let candidate = format!("{ts}-{slug}.md");
                    validate_ad_hoc_filename(&candidate)?;
                    let target = notes_dir.join(&candidate);
                    match OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)
                    {
                        Ok(f) => {
                            chosen = Some((candidate, f));
                            break;
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(err) => return Err(err.into()),
                    }
                }
                chosen.ok_or_else(|| MemoriesError::AdHocNoteAlreadyExists {
                    filename: format!("{ts}-{base_slug}.md"),
                })?
            }
        };

        file.write_all(final_body.as_bytes())?;
        file.flush()?;

        if cache_safe {
            let _ = ledger.record(
                &self.config.cache_dir,
                WriteLedgerEntry {
                    filename: filename.clone(),
                    content_hash,
                    source_agent,
                    created_at: Local::now().to_rfc3339(),
                },
            );
        }

        Ok(AddAdHocMemoryNoteResponse {
            relative_path: format!("extensions/ad_hoc/notes/{filename}"),
            filename,
            deduplicated: false,
        })
    }

    fn ensure_notes_dir(&self) -> Result<PathBuf, MemoriesError> {
        ensure_directory(self.root())?;
        let mut path = self.root().to_path_buf();
        for component in AD_HOC_NOTES_DIR {
            path.push(component);
            ensure_directory(&path)?;
        }
        Ok(path)
    }

    /// Replicates Codex `prompts.rs` (`memory_summary.md` middle-truncated at ~2,500 tokens)
    /// and conservatively overlays any `extensions/ad_hoc/notes/*.md` that cannot be proven
    /// consolidated yet (accounting for Phase 2 diff->write race window).
    pub fn get_summary(
        &self,
        include_pending_notes: bool,
    ) -> Result<SummaryResponse, MemoriesError> {
        let summary_path = resolve_scoped_path(self.root(), Some("memory_summary.md"))?;
        let summary_meta = metadata_or_none(&summary_path)?;

        let (summary_text, summary_mtime, summary_truncated) = match summary_meta {
            Some(meta) => {
                reject_symlink("memory_summary.md", &meta)?;
                if !meta.is_file() {
                    return Err(MemoriesError::NotFile {
                        path: "memory_summary.md".into(),
                    });
                }
                let raw = std::fs::read_to_string(&summary_path)?;
                let safe_full = redact_secrets_preserving_lines(&raw);
                let trimmed = safe_full.trim();
                let (clipped, trunc) = truncate_middle_by_tokens(trimmed, SUMMARY_TOKEN_LIMIT);
                (clipped, meta.modified().ok(), trunc)
            }
            None => (String::new(), None, false),
        };

        let pending_notes = if include_pending_notes {
            self.collect_pending_notes_conservative(summary_mtime)?
        } else {
            Vec::new()
        };

        Ok(SummaryResponse {
            memories_root: self.root().display().to_string(),
            summary_updated_at: summary_mtime.map(format_system_time_local),
            memory_summary: summary_text,
            truncated: summary_truncated,
            pending_ad_hoc_notes: pending_notes,
        })
    }

    /// Lists all notes in `extensions/ad_hoc/notes/` using unified scoped path checks and
    /// honest consolidation status (`pending_consolidation` / `unconfirmed_race_window` / `unconfirmed_older`).
    pub fn list_pending_notes(&self, limit: usize) -> Result<PendingNotesResponse, MemoriesError> {
        let summary_path = resolve_scoped_path(self.root(), Some("memory_summary.md"))?;
        let summary_mtime = metadata_or_none(&summary_path)?
            .filter(|m| !m.file_type().is_symlink() && m.is_file())
            .and_then(|m| m.modified().ok());

        let notes_dir = resolve_scoped_path(self.root(), Some("extensions/ad_hoc/notes"))?;
        let mut items = Vec::new();
        if let Some(dir_meta) = metadata_or_none(&notes_dir)? {
            reject_symlink("extensions/ad_hoc/notes", &dir_meta)?;
            if dir_meta.is_dir() {
                for (path, file_type) in read_sorted_dir_entries(&notes_dir)? {
                    if is_hidden_path(&path) || file_type.is_symlink() || !file_type.is_file() {
                        continue;
                    }
                    let Some(name) = path.file_name().map(|s| s.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if !name.ends_with(".md") {
                        continue;
                    }
                    let mtime = metadata_or_none(&path)?.and_then(|m| m.modified().ok());
                    let status = classify_note_status(mtime, summary_mtime);
                    let raw = std::fs::read_to_string(&path).unwrap_or_default();
                    let safe = redact_secrets_preserving_lines(&raw);
                    let preview = truncate_middle_chars_strict(safe.trim(), 400);
                    items.push(AdHocNoteRecord {
                        filename: name.clone(),
                        relative_path: format!("extensions/ad_hoc/notes/{name}"),
                        modified_at: mtime.map(format_system_time_local),
                        status: status.to_string(),
                        preview,
                    });
                }
            }
        }

        items.reverse();
        let total = items.len();
        items.truncate(limit.clamp(1, 200));

        Ok(PendingNotesResponse {
            summary_updated_at: summary_mtime.map(format_system_time_local),
            total_notes: total,
            notes: items,
        })
    }

    fn collect_pending_notes_conservative(
        &self,
        summary_mtime: Option<SystemTime>,
    ) -> Result<Vec<PendingNoteOverlay>, MemoriesError> {
        let notes_dir = resolve_scoped_path(self.root(), Some("extensions/ad_hoc/notes"))?;
        let Some(dir_meta) = metadata_or_none(&notes_dir)? else {
            return Ok(Vec::new());
        };
        reject_symlink("extensions/ad_hoc/notes", &dir_meta)?;
        if !dir_meta.is_dir() {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        for (path, file_type) in read_sorted_dir_entries(&notes_dir)? {
            if is_hidden_path(&path) || file_type.is_symlink() || !file_type.is_file() {
                continue;
            }
            let Some(name) = path.file_name().map(|s| s.to_string_lossy().to_string()) else {
                continue;
            };
            if !name.ends_with(".md") {
                continue;
            }
            let mtime = metadata_or_none(&path)?.and_then(|m| m.modified().ok());
            let status = classify_note_status(mtime, summary_mtime);
            if status == "unconfirmed_older" {
                continue;
            }
            let raw = std::fs::read_to_string(&path).unwrap_or_default();
            let safe = redact_secrets_preserving_lines(&raw);
            let clipped = truncate_middle_chars_strict(safe.trim(), 1_200);
            out.push(PendingNoteOverlay {
                filename: name.clone(),
                relative_path: format!("extensions/ad_hoc/notes/{name}"),
                modified_at: mtime.map(format_system_time_local),
                status: status.to_string(),
                content: clipped,
            });
        }
        out.reverse();
        out.truncate(15);
        Ok(out)
    }

    /// Lists Codex auto-distilled skills under `memories/skills/*/SKILL.md` with full scoped path checks.
    pub fn list_skills(&self) -> Result<Vec<SkillEntry>, MemoriesError> {
        let skills_dir = resolve_scoped_path(self.root(), Some("skills"))?;
        let Some(dir_meta) = metadata_or_none(&skills_dir)? else {
            return Ok(Vec::new());
        };
        reject_symlink("skills", &dir_meta)?;
        if !dir_meta.is_dir() {
            return Ok(Vec::new());
        }

        let mut skills = Vec::new();
        for (path, file_type) in read_sorted_dir_entries(&skills_dir)? {
            if is_hidden_path(&path) || file_type.is_symlink() || !file_type.is_dir() {
                continue;
            }
            let skill_file = path.join("SKILL.md");
            if let Some(meta) = metadata_or_none(&skill_file)?
                && !meta.file_type().is_symlink()
                && meta.is_file()
            {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let raw = std::fs::read_to_string(&skill_file).unwrap_or_default();
                let safe = redact_secrets_preserving_lines(&raw);
                let description =
                    extract_frontmatter_field(&safe, "description").unwrap_or_else(|| {
                        safe.lines()
                            .find(|l| !l.trim().is_empty() && !l.trim().starts_with("---"))
                            .unwrap_or("")
                            .trim()
                            .to_string()
                    });
                skills.push(SkillEntry {
                    name: name.clone(),
                    relative_path: format!("skills/{name}/SKILL.md"),
                    description,
                });
            }
        }
        Ok(skills)
    }
}

/// Conservatively classifies note status without claiming unproven consumption:
/// - `pending_consolidation`: newer than `memory_summary.md` (or summary missing)
/// - `unconfirmed_race_window`: written within `CONSOLIDATION_RACE_MARGIN_SECS` before `memory_summary.md`
///   (may have missed Phase 2's earlier workspace diff snapshot, so kept in live overlay!)
/// - `unconfirmed_older`: older than summary minus safety margin
fn classify_note_status(
    note_mtime: Option<SystemTime>,
    summary_mtime: Option<SystemTime>,
) -> &'static str {
    let Some(n_t) = note_mtime else {
        return "unconfirmed_race_window";
    };
    let Some(s_t) = summary_mtime else {
        return "pending_consolidation";
    };
    if n_t > s_t {
        return "pending_consolidation";
    }
    let race_cutoff = s_t
        .checked_sub(StdDuration::from_secs(CONSOLIDATION_RACE_MARGIN_SECS))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if n_t >= race_cutoff {
        "unconfirmed_race_window"
    } else {
        "unconfirmed_older"
    }
}

// ============================================================================
// Request / Response DTOs
// ============================================================================

#[derive(Debug, Clone)]
pub struct ListMemoriesRequest {
    pub path: Option<String>,
    pub cursor: Option<String>,
    pub max_results: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListMemoriesResponse {
    pub path: Option<String>,
    pub entries: Vec<MemoryEntry>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryEntry {
    pub path: String,
    pub entry_type: MemoryEntryType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEntryType {
    File,
    Directory,
}

#[derive(Debug, Clone)]
pub struct ReadMemoryRequest {
    pub path: String,
    pub line_offset: usize,
    pub max_lines: Option<usize>,
    pub max_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadMemoryResponse {
    pub path: String,
    pub start_line_number: usize,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct SearchMemoriesRequest {
    pub queries: Vec<String>,
    pub match_mode: SearchMatchMode,
    pub path: Option<String>,
    pub cursor: Option<String>,
    pub context_lines: usize,
    pub case_sensitive: bool,
    pub normalized: bool,
    pub max_results: usize,
    pub max_chars: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchMemoriesResponse {
    pub queries: Vec<String>,
    pub match_mode: SearchMatchMode,
    pub path: Option<String>,
    pub matches: Vec<MemorySearchMatch>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SearchMatchMode {
    Any,
    AllOnSameLine,
    AllWithinLines { line_count: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemorySearchMatch {
    pub path: String,
    pub match_line_number: usize,
    pub content_start_line_number: usize,
    pub content: String,
    pub matched_queries: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AddAdHocMemoryNoteRequest {
    pub filename: Option<String>,
    pub slug: Option<String>,
    pub note: String,
    pub source_agent: Option<String>,
    pub category: Option<String>,
    pub supersedes: Option<String>,
    pub force_duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddAdHocMemoryNoteResponse {
    pub filename: String,
    pub relative_path: String,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryResponse {
    pub memories_root: String,
    pub summary_updated_at: Option<String>,
    pub memory_summary: String,
    pub truncated: bool,
    pub pending_ad_hoc_notes: Vec<PendingNoteOverlay>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingNoteOverlay {
    pub filename: String,
    pub relative_path: String,
    pub modified_at: Option<String>,
    pub status: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingNotesResponse {
    pub summary_updated_at: Option<String>,
    pub total_notes: usize,
    pub notes: Vec<AdHocNoteRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdHocNoteRecord {
    pub filename: String,
    pub relative_path: String,
    pub modified_at: Option<String>,
    pub status: String,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillEntry {
    pub name: String,
    pub relative_path: String,
    pub description: String,
}

// ============================================================================
// Helpers
// ============================================================================

fn parse_cursor(cursor: Option<&str>) -> Result<usize, MemoriesError> {
    match cursor {
        Some(c) => c
            .parse::<usize>()
            .map_err(|_| MemoriesError::invalid_cursor(c, "must be a non-negative integer")),
        None => Ok(0),
    }
}

fn ensure_directory(path: &Path) -> Result<(), MemoriesError> {
    match metadata_or_none(path)? {
        Some(metadata) => {
            reject_symlink(&path.display().to_string(), &metadata)?;
            if metadata.is_dir() {
                return Ok(());
            }
            return Err(MemoriesError::invalid_path(
                path.display().to_string(),
                "must be a directory",
            ));
        }
        None => std::fs::create_dir(path)?,
    }

    let Some(metadata) = metadata_or_none(path)? else {
        return Err(MemoriesError::NotFound {
            path: path.display().to_string(),
        });
    };
    reject_symlink(&path.display().to_string(), &metadata)?;
    if !metadata.is_dir() {
        return Err(MemoriesError::invalid_path(
            path.display().to_string(),
            "must be a directory",
        ));
    }
    Ok(())
}

/// Exact filename validation matching upstream `codex-rs/ext/memories/src/local/ad_hoc_note.rs`.
pub fn validate_ad_hoc_filename(filename: &str) -> Result<(), MemoriesError> {
    if filename.len() > AD_HOC_NOTE_FILENAME_MAX_BYTES {
        return Err(MemoriesError::invalid_filename(
            filename,
            "must be at most 128 bytes",
        ));
    }
    let Some(stem) = filename.strip_suffix(".md") else {
        return Err(MemoriesError::invalid_filename(
            filename,
            "must end with .md",
        ));
    };
    let Some(slug) = stem.get(TIMESTAMP_PREFIX_LEN..) else {
        return Err(MemoriesError::invalid_filename(
            filename,
            "must use YYYY-MM-DDTHH-MM-SS-<slug>.md",
        ));
    };
    if !has_valid_timestamp_prefix(stem) {
        return Err(MemoriesError::invalid_filename(
            filename,
            "must use YYYY-MM-DDTHH-MM-SS-<slug>.md",
        ));
    }
    if slug.is_empty() || slug.len() > AD_HOC_NOTE_SLUG_MAX_BYTES {
        return Err(MemoriesError::invalid_filename(
            filename,
            "slug must be 1 to 80 bytes",
        ));
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(MemoriesError::invalid_filename(
            filename,
            "slug must contain only lowercase ASCII letters, digits, or hyphens",
        ));
    }
    Ok(())
}

fn has_valid_timestamp_prefix(stem: &str) -> bool {
    let b = stem.as_bytes();
    b.len() > TIMESTAMP_PREFIX_LEN
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b'-'
        && b[16] == b'-'
        && b[19] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[14..16].iter().all(u8::is_ascii_digit)
        && b[17..19].iter().all(u8::is_ascii_digit)
}

pub fn sanitize_slug(input: &str) -> String {
    let mut slug = String::new();
    let mut prev_hyphen = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_hyphen = false;
        } else if !prev_hyphen && !slug.is_empty() {
            slug.push('-');
            prev_hyphen = true;
        }
        if slug.len() >= 60 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "note".to_string()
    } else {
        slug
    }
}

fn sanitize_single_line_meta(
    field: &str,
    value: Option<&str>,
) -> Result<Option<String>, MemoriesError> {
    let Some(raw) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.contains('\n') || raw.contains('\r') {
        return Err(MemoriesError::WriteRejected(format!(
            "metadata field '{field}' must be a single line"
        )));
    }
    if raw.len() > 256 {
        return Err(MemoriesError::WriteRejected(format!(
            "metadata field '{field}' exceeds 256 bytes"
        )));
    }
    Ok(Some(raw.to_string()))
}

fn yaml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

fn format_ad_hoc_note_body(
    note: &str,
    source_agent: Option<&str>,
    category: Option<&str>,
    supersedes: Option<&str>,
) -> String {
    let mut meta_lines = Vec::new();
    if let Some(agent) = source_agent {
        meta_lines.push(format!("source_agent: {}", yaml_quote(agent)));
    }
    if let Some(cat) = category {
        meta_lines.push(format!("category: {}", yaml_quote(cat)));
    }
    if let Some(sup) = supersedes {
        meta_lines.push(format!("supersedes: {}", yaml_quote(sup)));
    }
    if meta_lines.is_empty() {
        let mut s = note.to_string();
        if !s.ends_with('\n') {
            s.push('\n');
        }
        return s;
    }
    meta_lines.push(format!(
        "recorded_at: {}",
        yaml_quote(&Local::now().to_rfc3339())
    ));
    if let Some((existing_header, body)) = split_yaml_frontmatter(note) {
        let mut combined_header = existing_header.trim_end().to_string();
        if !combined_header.is_empty() {
            combined_header.push('\n');
        }
        combined_header.push_str(&meta_lines.join("\n"));
        let mut out = format!("---\n{combined_header}\n---\n{body}");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    format!("---\n{}\n---\n\n{}\n", meta_lines.join("\n"), note)
}

fn line_start_byte_offset(content: &str, line_offset: usize) -> Result<usize, MemoriesError> {
    if line_offset == 1 {
        return Ok(0);
    }
    let mut current_line = 1;
    for (idx, ch) in content.char_indices() {
        if ch == '\n' {
            current_line += 1;
            if current_line == line_offset {
                return Ok(idx + 1);
            }
        }
    }
    Err(MemoriesError::LineOffsetExceedsFileLength)
}

fn line_end_byte_offset(content: &str, start_byte: usize, max_lines: Option<usize>) -> usize {
    let Some(max_lines) = max_lines else {
        return content.len();
    };
    let mut lines_seen = 1;
    for (rel_idx, ch) in content[start_byte..].char_indices() {
        if ch == '\n' {
            if lines_seen == max_lines {
                return start_byte + rel_idx + 1;
            }
            lines_seen += 1;
        }
    }
    content.len()
}

/// Codex-native middle truncation preserving head and tail (`codex-rs/utils/string/src/truncate.rs`).
pub fn truncate_middle_by_tokens(text: &str, max_tokens: usize) -> (String, bool) {
    let max_bytes = max_tokens.saturating_mul(4);
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let left_budget = max_bytes / 2;
    let right_budget = max_bytes - left_budget;
    let prefix_end = text.floor_char_boundary(left_budget);
    let suffix_start = text.ceil_char_boundary(text.len().saturating_sub(right_budget));
    let removed_tokens = (text.len().saturating_sub(max_bytes)).div_ceil(4);
    let marker = format!("\n…{removed_tokens} tokens truncated…\n");
    (
        format!("{}{}{}", &text[..prefix_end], marker, &text[suffix_start..]),
        true,
    )
}

/// Strictly bounded middle truncation so output byte length never exceeds `max_bytes`.
pub fn truncate_middle_chars_strict(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let marker = "…[truncated]…";
    let Some(content_budget) = max_bytes.checked_sub(marker.len()) else {
        return text[..text.floor_char_boundary(max_bytes)].to_string();
    };
    let left_budget = content_budget / 2;
    let right_budget = content_budget - left_budget;
    let prefix_end = text.floor_char_boundary(left_budget);
    let suffix_start = text.ceil_char_boundary(text.len().saturating_sub(right_budget));
    format!("{}{}{}", &text[..prefix_end], marker, &text[suffix_start..])
}

fn format_system_time_local(st: SystemTime) -> String {
    let dt: DateTime<Local> = st.into();
    dt.to_rfc3339()
}

pub(crate) fn split_yaml_frontmatter(raw: &str) -> Option<(&str, &str)> {
    let rest = raw
        .strip_prefix("---\r\n")
        .or_else(|| raw.strip_prefix("---\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.strip_suffix('\n').unwrap_or(line);
        let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
        if trimmed == "---" {
            let header = rest[..offset]
                .strip_suffix("\r\n")
                .or_else(|| rest[..offset].strip_suffix('\n'))
                .unwrap_or(&rest[..offset]);
            let body = &rest[offset + line.len()..];
            return Some((header, body));
        }
        offset += line.len();
    }
    None
}

fn extract_frontmatter_field(content: &str, field: &str) -> Option<String> {
    let (header, _) = split_yaml_frontmatter(content)?;
    let prefix = format!("{field}:");
    for line in header.lines() {
        if let Some(val) = line.trim().strip_prefix(&prefix) {
            return Some(val.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    None
}

// ============================================================================
// Search Matcher
// ============================================================================

struct SearchMatcher {
    queries: Vec<String>,
    prepared_queries: Vec<String>,
    comparison: SearchComparison,
    match_mode: SearchMatchMode,
}

impl SearchMatcher {
    fn new(
        queries: Vec<String>,
        match_mode: SearchMatchMode,
        case_sensitive: bool,
        normalized: bool,
    ) -> Result<Self, MemoriesError> {
        let comparison = SearchComparison {
            case_sensitive,
            normalized,
        };
        let prepared_queries = queries
            .iter()
            .map(|q| comparison.prepare(q).into_owned())
            .collect::<Vec<_>>();
        if prepared_queries.iter().any(String::is_empty) {
            return Err(MemoriesError::EmptyQuery);
        }
        Ok(Self {
            queries,
            prepared_queries,
            comparison,
            match_mode,
        })
    }

    fn matched_query_flags(&self, line: &str) -> Vec<bool> {
        let prepared = self.comparison.prepare(line);
        self.prepared_queries
            .iter()
            .map(|q| prepared.as_ref().contains(q))
            .collect()
    }

    fn matched_queries(&self, flags: &[bool]) -> Vec<String> {
        self.queries
            .iter()
            .zip(flags)
            .filter(|&(_q, &m)| m)
            .map(|(q, &_m)| q.clone())
            .collect()
    }
}

#[derive(Clone, Copy)]
struct SearchComparison {
    case_sensitive: bool,
    normalized: bool,
}

impl SearchComparison {
    fn prepare<'a>(self, value: &'a str) -> Cow<'a, str> {
        if self.case_sensitive && !self.normalized {
            return Cow::Borrowed(value);
        }
        let value = if self.case_sensitive {
            Cow::Borrowed(value)
        } else {
            Cow::Owned(value.to_lowercase())
        };
        if !self.normalized {
            return value;
        }
        Cow::Owned(value.chars().filter(|ch| ch.is_alphanumeric()).collect())
    }
}

fn build_search_match(
    root: &Path,
    path: &Path,
    lines: &[&str],
    match_start_index: usize,
    match_end_index: usize,
    context_lines: usize,
    matched_queries: Vec<String>,
) -> MemorySearchMatch {
    let content_start_index = match_start_index.saturating_sub(context_lines);
    let content_end_index = match_end_index
        .saturating_add(context_lines)
        .saturating_add(1)
        .min(lines.len());
    MemorySearchMatch {
        path: display_relative_path(root, path),
        match_line_number: match_start_index + 1,
        content_start_line_number: content_start_index + 1,
        content: lines[content_start_index..content_end_index].join("\n"),
        matched_queries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn make_backend() -> (tempfile::TempDir, tempfile::TempDir, LocalMemoriesBackend) {
        let home = tempdir().unwrap();
        let cache = tempdir().unwrap();
        let mem = home.path().join("memories");
        fs::create_dir_all(&mem).unwrap();
        let cfg = BackendConfig {
            codex_home: home.path().to_path_buf(),
            memories_root: mem,
            cache_dir: cache.path().to_path_buf(),
        };
        (home, cache, LocalMemoriesBackend::new(cfg))
    }

    #[test]
    fn test_detect_memories_root_respects_config_toml_v2() {
        let home = tempdir().unwrap();
        fs::create_dir_all(home.path().join("memories")).unwrap();
        fs::create_dir_all(home.path().join("memories_v2")).unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[memories]\nversion = \"v2\"\n",
        )
        .unwrap();
        assert_eq!(
            detect_memories_root(home.path()),
            home.path().join("memories_v2")
        );
    }

    #[test]
    fn test_filename_validation_matches_codex_spec() {
        assert!(validate_ad_hoc_filename("2026-11-28T15-30-00-user-pref.md").is_ok());
        assert!(validate_ad_hoc_filename("2026-11-28T15-30-00--leading-hyphen.md").is_ok());
        assert!(validate_ad_hoc_filename("2026-11-28T15-30-00-Upper.md").is_err());
        assert!(validate_ad_hoc_filename("bad.md").is_err());
        assert!(validate_ad_hoc_filename("2026-11-28T15-30-00-ok.txt").is_err());
    }

    #[test]
    fn test_add_ad_hoc_note_checks_metadata_secrets_and_explicit_filename_order() {
        let (_home, _cache, backend) = make_backend();

        // Secret in category must be rejected
        let meta_secret = backend.add_ad_hoc_note(AddAdHocMemoryNoteRequest {
            filename: None,
            slug: Some("meta".into()),
            note: "Benign note".into(),
            source_agent: Some("antigravity".into()),
            category: Some("ghp_1234567890abcdef1234567890".into()),
            supersedes: None,
            force_duplicate: false,
        });
        assert!(matches!(meta_secret, Err(MemoriesError::WriteRejected(_))));

        // Normal write
        let r1 = backend
            .add_ad_hoc_note(AddAdHocMemoryNoteRequest {
                filename: None,
                slug: Some("case-test".into()),
                note: "Path is /Users/Alice/App".into(),
                source_agent: Some("antigravity".into()),
                category: Some("preference".into()),
                supersedes: None,
                force_duplicate: false,
            })
            .unwrap();
        assert!(!r1.deduplicated);

        // Case-sensitive fix is NOT deduplicated!
        let r2 = backend
            .add_ad_hoc_note(AddAdHocMemoryNoteRequest {
                filename: None,
                slug: Some("case-test".into()),
                note: "Path is /Users/alice/app".into(),
                source_agent: Some("antigravity".into()),
                category: Some("preference".into()),
                supersedes: None,
                force_duplicate: false,
            })
            .unwrap();
        assert!(!r2.deduplicated);

        // Invalid explicit filename fails EVEN if body matches earlier note
        let bad_explicit = backend.add_ad_hoc_note(AddAdHocMemoryNoteRequest {
            filename: Some("INVALID.md".into()),
            slug: None,
            note: "Path is /Users/Alice/App".into(),
            source_agent: None,
            category: None,
            supersedes: None,
            force_duplicate: false,
        });
        assert!(matches!(
            bad_explicit,
            Err(MemoriesError::InvalidFilename { .. })
        ));

        // Valid explicit filename creates new file (no silent dedup)
        let ok_explicit = backend
            .add_ad_hoc_note(AddAdHocMemoryNoteRequest {
                filename: Some("2026-11-28T06-30-00-explicit-copy.md".into()),
                slug: None,
                note: "Path is /Users/Alice/App".into(),
                source_agent: None,
                category: None,
                supersedes: None,
                force_duplicate: false,
            })
            .unwrap();
        assert!(!ok_explicit.deduplicated);
        assert_eq!(ok_explicit.filename, "2026-11-28T06-30-00-explicit-copy.md");
    }

    #[test]
    fn test_read_redacts_before_slicing_and_handles_dot_slash_57091_and_middle_truncation() {
        let (_home, _cache, backend) = make_backend();
        let notes_dir = backend.root().join("extensions/ad_hoc/notes");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(
            notes_dir.join("2026-11-28T06-00-00-pem.md"),
            "header\n-----BEGIN PRIVATE KEY-----\nSECRET_MIDDLE_LINE\n-----END PRIVATE KEY-----\nfooter\n",
        )
        .unwrap();

        // Reading strictly line 3 inside a PEM block via `./rollout_summaries/` must:
        // 1) fallback via #57091 on normalized path;
        // 2) NOT leak SECRET_MIDDLE_LINE!
        let read = backend
            .read(ReadMemoryRequest {
                path: "./rollout_summaries/2026-11-28T06-00-00-pem.md".into(),
                line_offset: 3,
                max_lines: Some(1),
                max_tokens: 1000,
            })
            .unwrap();
        assert_eq!(
            read.path,
            "extensions/ad_hoc/notes/2026-11-28T06-00-00-pem.md"
        );
        assert!(!read.content.contains("SECRET_MIDDLE_LINE"));

        // Middle truncation preserves both head and tail
        let long = format!("HEAD_MARKER {} TAIL_MARKER", "x".repeat(2000));
        let (trunc, was_trunc) = truncate_middle_by_tokens(&long, 50);
        assert!(was_trunc);
        assert!(trunc.contains("HEAD_MARKER"));
        assert!(trunc.contains("TAIL_MARKER"));
    }

    #[test]
    fn test_first_match_budget() {
        let (_home, _cache, backend) = make_backend();
        fs::write(
            backend.root().join("MEMORY.md"),
            format!("HIT {}\nHIT second\n", "z".repeat(2000)),
        )
        .unwrap();

        // First match exceeding max_chars must be clipped AND cursor advances to 1
        let s = backend
            .search(SearchMemoriesRequest {
                queries: vec!["HIT".into()],
                match_mode: SearchMatchMode::Any,
                path: Some("MEMORY.md".into()),
                cursor: None,
                context_lines: 0,
                case_sensitive: true,
                normalized: false,
                max_results: 10,
                max_chars: Some(200),
            })
            .unwrap();
        assert_eq!(s.matches.len(), 1);
        assert!(s.matches[0].content.len() <= 200);
        assert!(s.truncated);
        assert_eq!(s.next_cursor.as_deref(), Some("1"));
    }

    #[test]
    fn test_crlf_skill_frontmatter_note_hr_metadata_and_profile_toml_scope() {
        let (_home, _cache, backend) = make_backend();
        // 1. CRLF SKILL.md frontmatter must extract description properly.
        let skill_dir = backend.root().join("skills").join("win-skill");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\r\nname: win-skill\r\ndescription: \"CRLF skill desc\"\r\n---\r\n\r\nBody\r\n",
        )
        .unwrap();
        let skills = backend.list_skills().unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].description, "CRLF skill desc");

        // 2. Horizontal rule `---\n` in note body must NOT silently drop explicit metadata.
        let hr_note = backend
            .add_ad_hoc_note(AddAdHocMemoryNoteRequest {
                filename: None,
                slug: Some("hr-meta".into()),
                note: "---\nPrefer concise diffs.".into(),
                source_agent: Some("claude".into()),
                category: Some("preference".into()),
                supersedes: Some("verbose diffs".into()),
                force_duplicate: false,
            })
            .unwrap();
        let written = fs::read_to_string(backend.root().join(&hr_note.relative_path)).unwrap();
        assert!(written.contains("category: \"preference\""));
        assert!(written.contains("supersedes: \"verbose diffs\""));
        assert!(written.contains("Prefer concise diffs."));

        // 3. Profile-scoped dotted keys in config.toml must NOT override root memory version.
        let isolated = tempdir().unwrap();
        fs::write(
            isolated.path().join("config.toml"),
            "[profiles.experiment]\nmemories.version = \"v2\"\nfeatures.memories = true\n",
        )
        .unwrap();
        assert_eq!(
            detect_memories_root(isolated.path()),
            isolated.path().join("memories")
        );
    }
}
