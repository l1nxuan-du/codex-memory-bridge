// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Local, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::DEFAULT_ACTIVITY_MAX_CHARS;
use crate::backend::{LocalMemoriesBackend, truncate_middle_chars_strict};
use crate::error::MemoriesError;
use crate::path::{
    is_hidden_path, metadata_or_none, read_sorted_dir_entries, reject_symlink, resolve_scoped_path,
};
use crate::redact::redact_secrets_preserving_lines;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ActivityGranularity {
    #[default]
    Auto,
    #[serde(rename = "6h")]
    SixHour,
    #[serde(rename = "10min")]
    TenMin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ActivitySection {
    Overview,
    #[default]
    MemorySummary,
    UserContext,
    Full,
}

#[derive(Debug, Clone)]
pub struct RecentActivityRequest {
    pub hours_back: u32,
    pub granularity: ActivityGranularity,
    pub section: ActivitySection,
    pub app_filter: Option<String>,
    pub limit: usize,
    pub max_chars: usize,
}

impl Default for RecentActivityRequest {
    fn default() -> Self {
        Self {
            hours_back: 24,
            granularity: ActivityGranularity::Auto,
            section: ActivitySection::MemorySummary,
            app_filter: None,
            limit: 12,
            max_chars: DEFAULT_ACTIVITY_MAX_CHARS,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentActivityResponse {
    pub local_timezone: String,
    pub queried_at_local: String,
    pub hours_back: u32,
    pub granularity: ActivityGranularity,
    pub section: ActivitySection,
    pub total_available_in_window: usize,
    pub truncated: bool,
    pub entries: Vec<ActivityEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActivityEntry {
    pub relative_path: String,
    pub window: String,
    pub start_time_local: String,
    pub end_time_local: String,
    pub title: String,
    pub description: String,
    pub applications: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedResourceFile {
    path: PathBuf,
    relative_path: String,
    start_utc: DateTime<Utc>,
    end_utc: DateTime<Utc>,
    is_six_hour: bool,
}

#[derive(Debug, Clone)]
struct LoadedActivity {
    file: ParsedResourceFile,
    title: String,
    description: String,
    applications: Vec<String>,
    content: Option<String>,
}

impl LocalMemoriesBackend {
    /// First-class Chronicle/Skysight desktop activity reader:
    /// - Uses unified `resolve_scoped_path` (rejects symlinked root/extensions/skysight);
    /// - UTF-8 safe filename parsing (non-ASCII or malformed filenames are safely skipped, never panic);
    /// - Redacts full file text BEFORE section extraction;
    /// - In `Auto` mode, eliminates `10min` overlap strictly against MATCHED `6h` intervals
    ///   (preserving gaps and matching `10min` records when `app_filter` misses the `6h` arc);
    /// - Enforces `max_chars` budget on EVERY entry including the first.
    pub fn recent_activity(
        &self,
        request: RecentActivityRequest,
    ) -> Result<RecentActivityResponse, MemoriesError> {
        let resources_dir =
            resolve_scoped_path(self.root(), Some("extensions/skysight/resources"))?;
        let now_utc = Utc::now();
        let cutoff_utc = now_utc - Duration::hours(i64::from(request.hours_back.max(1)));

        let mut parsed = Vec::new();
        if let Some(dir_meta) = metadata_or_none(&resources_dir)? {
            reject_symlink("extensions/skysight/resources", &dir_meta)?;
            if dir_meta.is_dir() {
                for (path, file_type) in read_sorted_dir_entries(&resources_dir)? {
                    if is_hidden_path(&path) || file_type.is_symlink() || !file_type.is_file() {
                        continue;
                    }
                    if let Some(item) = parse_skysight_filename(&path)
                        && item.end_utc >= cutoff_utc
                    {
                        parsed.push(item);
                    }
                }
            }
        }

        // Filter by explicit granularity first (Auto keeps both until after app/section matching).
        let candidates: Vec<ParsedResourceFile> = match request.granularity {
            ActivityGranularity::SixHour => parsed.into_iter().filter(|p| p.is_six_hour).collect(),
            ActivityGranularity::TenMin => parsed.into_iter().filter(|p| !p.is_six_hour).collect(),
            ActivityGranularity::Auto => parsed,
        };

        let app_filter_lower = request
            .app_filter
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        // Load, redact complete file BEFORE slicing, and apply app/section filters.
        let mut matched: Vec<LoadedActivity> = Vec::new();
        for item in candidates {
            let raw = match std::fs::read_to_string(&item.path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let safe_full = redact_secrets_preserving_lines(&raw);
            let (fm, body) = split_frontmatter(&safe_full);

            if let Some(ref filter) = app_filter_lower {
                let matches_app = fm
                    .applications
                    .iter()
                    .any(|app| app.to_lowercase().contains(filter))
                    || fm.title.to_lowercase().contains(filter);
                if !matches_app {
                    continue;
                }
            }

            let content = match request.section {
                ActivitySection::Overview => None,
                ActivitySection::MemorySummary => Some(extract_memory_summary_section(body)),
                ActivitySection::UserContext => {
                    let uc = extract_user_context_section(body);
                    if uc.is_empty() {
                        continue;
                    }
                    Some(uc)
                }
                ActivitySection::Full => Some(body.trim().to_string()),
            };

            matched.push(LoadedActivity {
                file: item,
                title: fm.title,
                description: fm.description,
                applications: fm.applications,
                content,
            });
        }

        // In Auto mode, drop a 10min entry ONLY if it falls COMPLETELY inside a MATCHED 6h interval
        // (preserving 10min records that extend beyond the end of a 6h window!).
        let mut filtered: Vec<LoadedActivity> = if request.granularity == ActivityGranularity::Auto
        {
            let covered_6h: Vec<(DateTime<Utc>, DateTime<Utc>)> = matched
                .iter()
                .filter(|m| m.file.is_six_hour)
                .map(|m| (m.file.start_utc, m.file.end_utc))
                .collect();
            matched
                .into_iter()
                .filter(|m| {
                    m.file.is_six_hour
                        || !covered_6h
                            .iter()
                            .any(|&(s, e)| m.file.start_utc >= s && m.file.end_utc <= e)
                })
                .collect()
        } else {
            matched
        };

        // Newest first
        filtered.sort_by_key(|a| std::cmp::Reverse(a.file.start_utc));

        let total_matching = filtered.len();
        let limit = request.limit.clamp(1, 100);
        let mut entries = Vec::new();
        let mut used_chars = 0usize;
        let mut truncated = false;

        for mut item in filtered {
            if entries.len() >= limit {
                truncated = true;
                break;
            }

            let apps_len: usize = item.applications.iter().map(|a| a.len() + 4).sum();
            let meta_chars = item.title.len() + item.description.len() + apps_len + 96;
            let content_len = item.content.as_deref().map_or(0, str::len);
            let item_chars = meta_chars + content_len;

            if request.max_chars > 0 {
                if entries.is_empty() {
                    if item_chars > request.max_chars {
                        truncated = true;
                        let budget = request.max_chars;
                        // Strictly enforce budget across title + description + applications + content
                        let title_cap = (budget / 3).max(24).min(item.title.len());
                        if item.title.len() > title_cap {
                            item.title = truncate_middle_chars_strict(&item.title, title_cap);
                        }
                        let mut rem = budget.saturating_sub(item.title.len() + 32);
                        let desc_cap = if item.content.is_some() {
                            rem / 3
                        } else {
                            rem * 2 / 3
                        };
                        if item.description.len() > desc_cap {
                            item.description =
                                truncate_middle_chars_strict(&item.description, desc_cap.max(16));
                        }
                        rem = rem.saturating_sub(item.description.len());
                        // Trim applications list to fit remaining metadata allowance
                        let apps_budget = if item.content.is_some() { rem / 4 } else { rem };
                        let mut kept_apps = Vec::new();
                        let mut used_apps = 0usize;
                        for app in item.applications {
                            if used_apps + app.len() + 4 <= apps_budget {
                                used_apps += app.len() + 4;
                                kept_apps.push(app);
                            } else {
                                break;
                            }
                        }
                        item.applications = kept_apps;
                        rem = rem.saturating_sub(used_apps);
                        if let Some(ref c) = item.content
                            && c.len() > rem
                        {
                            item.content = Some(truncate_middle_chars_strict(c, rem.max(24)));
                        }
                    }
                } else if used_chars + item_chars > request.max_chars {
                    truncated = true;
                    break;
                }
            }

            let actual_apps_len: usize = item.applications.iter().map(|a| a.len() + 4).sum();
            let actual_chars = item.title.len()
                + item.description.len()
                + actual_apps_len
                + item.content.as_deref().map_or(0, str::len)
                + 96;
            used_chars += actual_chars;

            let start_local: DateTime<Local> = item.file.start_utc.with_timezone(&Local);
            let end_local: DateTime<Local> = item.file.end_utc.with_timezone(&Local);

            entries.push(ActivityEntry {
                relative_path: item.file.relative_path,
                window: if item.file.is_six_hour { "6h" } else { "10min" }.to_string(),
                start_time_local: start_local.to_rfc3339(),
                end_time_local: end_local.to_rfc3339(),
                title: item.title,
                description: item.description,
                applications: item.applications,
                content: item.content,
            });
        }

        let now_local = Local::now();
        Ok(RecentActivityResponse {
            local_timezone: now_local.format("%:z").to_string(),
            queried_at_local: now_local.to_rfc3339(),
            hours_back: request.hours_back,
            granularity: request.granularity,
            section: request.section,
            total_available_in_window: total_matching,
            truncated,
            entries,
        })
    }
}

/// UTF-8 safe Skysight filename parser (never panics on non-ASCII or arbitrary `.md` names).
fn parse_skysight_filename(path: &Path) -> Option<ParsedResourceFile> {
    let name = path.file_name()?.to_str()?;
    if !name.ends_with(".md") {
        return None;
    }
    let ts_str = name.get(..19)?;
    if name.get(19..20)? != "-" {
        return None;
    }
    if !ts_str.is_ascii() {
        return None;
    }
    let naive = NaiveDateTime::parse_from_str(ts_str, "%Y-%m-%dT%H-%M-%S").ok()?;
    let start_utc = Utc.from_utc_datetime(&naive);

    let rest = name.get(20..)?;
    let is_six_hour = if rest.contains("-6h-") {
        true
    } else if rest.contains("-10min-") {
        false
    } else {
        return None;
    };
    let end_utc = if is_six_hour {
        start_utc + Duration::hours(6)
    } else {
        start_utc + Duration::minutes(10)
    };

    Some(ParsedResourceFile {
        path: path.to_path_buf(),
        relative_path: format!("extensions/skysight/resources/{name}"),
        start_utc,
        end_utc,
        is_six_hour,
    })
}

#[derive(Debug, Default)]
struct SkysightFrontmatter {
    title: String,
    description: String,
    applications: Vec<String>,
}

fn split_frontmatter(raw: &str) -> (SkysightFrontmatter, &str) {
    let Some((header, body)) = crate::backend::split_yaml_frontmatter(raw) else {
        return (SkysightFrontmatter::default(), raw);
    };

    let mut fm = SkysightFrontmatter::default();
    for line in header.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("title:") {
            fm.title = unquote_yaml(v);
        } else if let Some(v) = trimmed.strip_prefix("description:") {
            fm.description = unquote_yaml(v);
        } else if let Some(v) = trimmed.strip_prefix("applications:") {
            let v = v.trim();
            if let Some(inner) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                fm.applications = inner
                    .split(',')
                    .map(unquote_yaml)
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }
    (fm, body)
}

fn unquote_yaml(s: &str) -> String {
    let t = s.trim();
    if ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
        && t.len() >= 2
    {
        return t[1..t.len() - 1].to_string();
    }
    t.to_string()
}

fn extract_memory_summary_section(body: &str) -> String {
    let mut collecting = false;
    let mut lines = Vec::new();
    for line in body.lines() {
        if line.starts_with("## ") {
            if line.trim().eq_ignore_ascii_case("## Memory summary") {
                collecting = true;
                lines.push(line);
                continue;
            } else if collecting {
                break;
            }
        } else if collecting {
            lines.push(line);
        }
    }
    if lines.is_empty() {
        truncate_middle_chars_strict(body.trim(), 1_500)
    } else {
        lines.join("\n").trim().to_string()
    }
}

fn extract_user_context_section(body: &str) -> String {
    let mut collecting = false;
    let mut lines = Vec::new();
    for line in body.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            if line
                .to_lowercase()
                .contains("important non-obvious context about the user")
            {
                collecting = true;
                continue;
            } else if collecting {
                break;
            }
        } else if collecting {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendConfig;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn test_auto_interval_dedup_gap_app_filter_and_non_ascii_safety() {
        let home = tempdir().unwrap();
        let cache = tempdir().unwrap();
        let mem = home.path().join("memories");
        let res_dir = mem.join("extensions/skysight/resources");
        fs::create_dir_all(&res_dir).unwrap();

        // Non-ASCII filename must NEVER panic!
        fs::write(
            res_dir.join("中文文件名非常长用来测试切分边界.md"),
            "ignored",
        )
        .unwrap();

        let now = Utc::now();
        let gap_10m = now - Duration::hours(14); // Earlier gap with NO 6h coverage
        let six_h_start = now - Duration::hours(7);
        let inside_10m_safari = six_h_start + Duration::hours(2);
        let newer_10m = six_h_start + Duration::hours(6) + Duration::minutes(10);

        let f_gap = format!(
            "{}-GAAA-10min-memory-summary.md",
            gap_10m.format("%Y-%m-%dT%H-%M-%S")
        );
        let f_6h = format!(
            "{}-ABCD-6h-memory-summary.md",
            six_h_start.format("%Y-%m-%dT%H-%M-%S")
        );
        let f_inside = format!(
            "{}-EFGH-10min-memory-summary.md",
            inside_10m_safari.format("%Y-%m-%dT%H-%M-%S")
        );
        let f_newer = format!(
            "{}-IJKL-10min-memory-summary.md",
            newer_10m.format("%Y-%m-%dT%H-%M-%S")
        );

        let sample = |title: &str, apps: &str| {
            format!(
                "---\ntitle: {title}\ndescription: Desc for {title}\napplications: [{apps}]\n---\n\n## Memory summary\n\nWorked on {title}.\n\n### Important non-obvious context about the user\n\n- Fact about {title}\n\n## Recording summary\n\nVerbose details.\n"
            )
        };

        fs::write(
            res_dir.join(&f_gap),
            sample("EarlierGap", "com.google.antigravity"),
        )
        .unwrap();
        fs::write(
            res_dir.join(&f_6h),
            sample("SixHourArc", "com.google.antigravity"),
        )
        .unwrap();
        fs::write(
            res_dir.join(&f_inside),
            sample("InsideSafari", "com.apple.Safari"),
        )
        .unwrap();
        fs::write(
            res_dir.join(&f_newer),
            sample("NewerTenMin", "com.google.antigravity"),
        )
        .unwrap();

        let backend = LocalMemoriesBackend::new(BackendConfig {
            codex_home: home.path().to_path_buf(),
            memories_root: mem,
            cache_dir: cache.path().to_path_buf(),
        });

        // 1. Unfiltered Auto keeps NewerTenMin, SixHourArc, AND EarlierGap (uncovered by any 6h), drops InsideSafari (covered by SixHourArc)
        let resp = backend
            .recent_activity(RecentActivityRequest {
                hours_back: 24,
                granularity: ActivityGranularity::Auto,
                section: ActivitySection::MemorySummary,
                app_filter: None,
                limit: 10,
                max_chars: 12_000,
            })
            .unwrap();
        let titles: Vec<&str> = resp.entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, vec!["NewerTenMin", "SixHourArc", "EarlierGap"]);

        // 2. Filtering for Safari keeps InsideSafari because SixHourArc did NOT match Safari!
        let safari = backend
            .recent_activity(RecentActivityRequest {
                hours_back: 24,
                granularity: ActivityGranularity::Auto,
                section: ActivitySection::MemorySummary,
                app_filter: Some("safari".into()),
                limit: 10,
                max_chars: 12_000,
            })
            .unwrap();
        assert_eq!(safari.entries.len(), 1);
        assert_eq!(safari.entries[0].title, "InsideSafari");
    }

    #[test]
    fn test_crlf_frontmatter_parsing() {
        let raw = "---\r\ntitle: \"Windows Arc\"\r\ndescription: \"CRLF summary\"\r\napplications: [\"com.microsoft.VSCode\", \"com.google.Chrome\"]\r\n---\r\n\r\n## Memory summary\r\nWorked on Rust.\r\n";
        let (fm, body) = split_frontmatter(raw);
        assert_eq!(fm.title, "Windows Arc");
        assert_eq!(fm.description, "CRLF summary");
        assert_eq!(
            fm.applications,
            vec!["com.microsoft.VSCode", "com.google.Chrome"]
        );
        assert!(extract_memory_summary_section(body).contains("Worked on Rust."));
    }
}
