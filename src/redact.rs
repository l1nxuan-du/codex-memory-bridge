// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::MemoriesError;

/// Unified secret/credential scanner used on BOTH write rejection and read redaction
/// so read and write paths can never disagree.
const SECRET_PREFIXES: &[&str] = &[
    "sk-proj-",
    "sk-ant-",
    "sk-or-",
    "sk-live-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "AIzaSy",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "AKIA",
    "ASIA",
    "eyJhbGciOi",
];

const PRIVATE_KEY_LABELS: &[&str] = &[
    "RSA PRIVATE KEY",
    "OPENSSH PRIVATE KEY",
    "EC PRIVATE KEY",
    "PRIVATE KEY",
    "ENCRYPTED PRIVATE KEY",
    "DSA PRIVATE KEY",
    "PGP PRIVATE KEY BLOCK",
];

const SECRET_FIELD_NAMES: &[&str] = &[
    "aws_secret_access_key",
    "secret_access_key",
    "client_secret",
    "api_secret",
    "private_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "bearer_token",
    "api_key",
    "apikey",
    "password",
    "passwd",
    "db_password",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct SecretSpan {
    start: usize,
    end: usize,
    replacement: &'static str,
    reason: &'static str,
}

fn is_placeholder_value(val: &str) -> bool {
    let lower = val.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.starts_with("[redacted")
        || lower.starts_with("<")
        || lower.starts_with("$")
        || lower.starts_with("${")
        || matches!(
            lower.as_str(),
            "true"
                | "false"
                | "null"
                | "none"
                | "empty"
                | "changeme"
                | "example"
                | "placeholder"
                | "xxx"
                | "xxxx"
                | "****"
                | "redacted"
        )
}

fn find_explicit_kv_secret_spans(text: &str, spans: &mut Vec<SecretSpan>) {
    let mut line_start = 0usize;
    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let lower = line.to_ascii_lowercase();
        for field in SECRET_FIELD_NAMES {
            let mut search_pos = 0usize;
            while let Some(rel) = lower[search_pos..].find(field) {
                let f_start = search_pos + rel;
                let f_end = f_start + field.len();
                search_pos = f_end;

                // Ensure field name boundary on the left (not middle of another word).
                if f_start > 0 {
                    let prev = line.as_bytes()[f_start - 1];
                    if prev.is_ascii_alphanumeric() || prev == b'_' {
                        continue;
                    }
                }
                // Optional closing quote right after field name (e.g. `"password": "..."`)
                let mut idx = f_end;
                let bytes = line.as_bytes();
                if idx < bytes.len() && (bytes[idx] == b'"' || bytes[idx] == b'\'') {
                    idx += 1;
                }
                while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                if idx >= bytes.len() || (bytes[idx] != b'=' && bytes[idx] != b':') {
                    continue;
                }
                idx += 1;
                while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                if idx >= bytes.len() {
                    continue;
                }

                // Extract quoted or unquoted value span on this line
                let (val_start, val_end, inner) = if bytes[idx] == b'"' || bytes[idx] == b'\'' {
                    let q = bytes[idx];
                    let content_start = idx + 1;
                    let content_end = line[content_start..]
                        .find(q as char)
                        .map(|r| content_start + r)
                        .unwrap_or(line.len());
                    (
                        content_start,
                        content_end,
                        &line[content_start..content_end],
                    )
                } else {
                    let content_start = idx;
                    let content_end = line[content_start..]
                        .find(|c: char| {
                            c.is_ascii_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '}')
                        })
                        .map(|r| content_start + r)
                        .unwrap_or(line.len());
                    (
                        content_start,
                        content_end,
                        &line[content_start..content_end],
                    )
                };

                if inner.len() >= 6 && !is_placeholder_value(inner) {
                    spans.push(SecretSpan {
                        start: line_start + val_start,
                        end: line_start + val_end,
                        replacement: "[REDACTED_SECRET]",
                        reason: "contains a plaintext credential field value",
                    });
                }
            }
        }
        line_start += raw_line.len();
    }
}

fn find_secret_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans = Vec::new();

    // 1. Complete PEM/PGP private key blocks matched strictly by identical label.
    for label in PRIVATE_KEY_LABELS {
        let begin_marker = format!("-----BEGIN {label}-----");
        let end_marker = format!("-----END {label}-----");
        let mut cursor = 0;
        while let Some(rel) = text[cursor..].find(&begin_marker) {
            let start = cursor + rel;
            let after_begin = start + begin_marker.len();
            let end = match text[after_begin..].find(&end_marker) {
                Some(end_rel) => after_begin + end_rel + end_marker.len(),
                None => text.len(),
            };
            spans.push(SecretSpan {
                start,
                end,
                replacement: "[REDACTED_PRIVATE_KEY]",
                reason: "contains a private key block",
            });
            cursor = end;
        }
    }

    // 2. All occurrences of known vendor prefixes.
    for prefix in SECRET_PREFIXES {
        let mut cursor = 0;
        while let Some(rel) = text[cursor..].find(prefix) {
            let start = cursor + rel;
            let body_start = start + prefix.len();
            let token_len = text[body_start..]
                .bytes()
                .take_while(|b| is_token_byte(*b))
                .count();
            let token_end = body_start + token_len;
            if token_len >= 12 {
                spans.push(SecretSpan {
                    start,
                    end: token_end,
                    replacement: "[REDACTED_SECRET]",
                    reason: "contains a token or API key pattern",
                });
            }
            cursor = token_end.max(body_start);
        }
    }

    // 3. All occurrences of generic OpenAI-style `sk-<24+ chars>` keys.
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find("sk-") {
        let start = cursor + rel;
        let body_start = start + 3;
        let token_len = text[body_start..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            .count();
        let token_end = body_start + token_len;
        if token_len >= 24 {
            spans.push(SecretSpan {
                start,
                end: token_end,
                replacement: "[REDACTED_SECRET]",
                reason: "contains an sk- API key pattern",
            });
        }
        cursor = token_end.max(body_start);
    }

    // 4. Explicit plaintext credential key-value fields (e.g. aws_secret_access_key, password).
    find_explicit_kv_secret_spans(text, &mut spans);

    // Sort & merge overlapping spans (preferring longer / earlier span).
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut merged: Vec<SecretSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(last) = merged.last_mut()
            && span.start <= last.end
        {
            if span.end > last.end {
                last.end = span.end;
            }
            continue;
        }
        merged.push(span);
    }
    merged
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

/// Returns `Some(reason)` if text appears to contain any raw secret/credential.
pub fn detect_secret(text: &str) -> Option<&'static str> {
    find_secret_spans(text).into_iter().next().map(|s| s.reason)
}

/// Masks every detected secret on the read path while preserving exact line count
/// (multi-line private key blocks are replaced with the same number of lines) so
/// 1-indexed line offsets and search line numbers stay accurate.
pub fn redact_secrets_preserving_lines(text: &str) -> String {
    let spans = find_secret_spans(text);
    if spans.is_empty() {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for span in spans {
        out.push_str(&text[pos..span.start]);
        let newline_count = text[span.start..span.end]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        out.push_str(span.replacement);
        for _ in 0..newline_count {
            out.push('\n');
        }
        pos = span.end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Alias for callers that don't care about line preservation.
pub fn redact_secrets(text: &str) -> String {
    redact_secrets_preserving_lines(text)
}

/// Exact 64-bit FNV-1a hash of the exact semantic payload (preserving case, whitespace,
/// and metadata such as `supersedes`, `category`, `source_agent`) so case-sensitive fixes
/// or differing `supersedes` are never silently deduplicated.
pub fn exact_content_hash(payload: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in payload.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteLedgerEntry {
    pub filename: String,
    pub content_hash: String,
    pub source_agent: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct WriteLedger {
    pub entries: Vec<WriteLedgerEntry>,
}

impl WriteLedger {
    pub fn ledger_path(cache_dir: &Path) -> PathBuf {
        cache_dir.join("write_ledger.json")
    }

    pub fn load(cache_dir: &Path) -> Self {
        let path = Self::ledger_path(cache_dir);
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn find_duplicate(&self, content_hash: &str) -> Option<&WriteLedgerEntry> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.content_hash == content_hash)
    }

    pub fn record(
        &mut self,
        cache_dir: &Path,
        entry: WriteLedgerEntry,
    ) -> Result<(), MemoriesError> {
        fs::create_dir_all(cache_dir)?;
        self.entries.push(entry);
        if self.entries.len() > 500 {
            let drain_count = self.entries.len() - 500;
            self.entries.drain(0..drain_count);
        }
        let target = Self::ledger_path(cache_dir);
        let tmp = cache_dir.join(format!("write_ledger.{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        let _ = fs::remove_file(&tmp);
        {
            use std::io::Write;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(&bytes)?;
            f.flush()?;
        }
        fs::rename(&tmp, &target)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unified_secret_detection_and_redaction() {
        // Second occurrence after a short example must still be detected & redacted
        let sample = "example ghp_short and real ghp_1234567890abcdef1234567890 and generic sk-abcdefghijklmnopqrstuvwxyz1234";
        assert!(detect_secret(sample).is_some());
        let redacted = redact_secrets(sample);
        assert!(redacted.contains("ghp_short"));
        assert!(!redacted.contains("1234567890abcdef"));
        assert!(!redacted.contains("abcdefghijklmnopqrstuvwxyz"));
    }

    #[test]
    fn test_private_key_block_redacts_full_matching_block_and_preserves_lines() {
        let sample = "before\n-----BEGIN RSA PRIVATE KEY-----\nlineA\n-----END OTHER-----\nlineB\n-----END RSA PRIVATE KEY-----\nafter\n";
        assert!(detect_secret(sample).is_some());
        let redacted = redact_secrets_preserving_lines(sample);
        assert_eq!(redacted.lines().count(), sample.lines().count());
        assert!(!redacted.contains("lineA"));
        assert!(!redacted.contains("lineB"));
        assert!(!redacted.contains("END RSA PRIVATE KEY"));
        assert!(redacted.contains("before"));
        assert!(redacted.contains("after"));
    }

    #[test]
    fn test_exact_hash_preserves_case_and_metadata() {
        assert_ne!(
            exact_content_hash("path=/Users/Alice/App"),
            exact_content_hash("path=/Users/alice/app")
        );
    }
}
