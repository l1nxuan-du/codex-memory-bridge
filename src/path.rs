use std::fs::{FileType, Metadata};
use std::path::{Component, Path, PathBuf};

use crate::error::MemoriesError;

/// Validates that the memories root itself (if it exists) is a real directory, not a symlink.
pub fn validate_memories_root(root: &Path) -> Result<(), MemoriesError> {
    if let Some(meta) = metadata_or_none(root)? {
        reject_symlink(&root.display().to_string(), &meta)?;
        if !meta.is_dir() {
            return Err(MemoriesError::invalid_path(
                root.display().to_string(),
                "memories root must be a directory",
            ));
        }
    }
    Ok(())
}

/// Exact port of `codex-rs/ext/memories/src/local/path.rs` + `local.rs` scoped path resolution,
/// strengthened with:
/// - memories root symlink rejection;
/// - case-insensitive `extensions/skysight` and `xcrun_db` exclusion (safe on macOS APFS!).
pub fn resolve_scoped_path(
    root: &Path,
    relative_path: Option<&str>,
    exclude_skysight: bool,
) -> Result<PathBuf, MemoriesError> {
    validate_memories_root(root)?;

    let Some(raw) = relative_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(root.to_path_buf());
    };

    let relative = Path::new(raw);
    if relative.is_absolute() {
        return Err(MemoriesError::invalid_path(
            raw,
            "must be relative to the memories root",
        ));
    }

    let mut normalized_components = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.starts_with('.') {
                    return Err(MemoriesError::NotFound {
                        path: raw.to_string(),
                    });
                }
                normalized_components.push(seg);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MemoriesError::invalid_path(
                    raw,
                    "must stay within the memories root",
                ));
            }
        }
    }

    if is_excluded_components(&normalized_components, exclude_skysight) {
        return Err(MemoriesError::NotFound {
            path: raw.to_string(),
        });
    }

    let mut scoped_path = root.to_path_buf();
    for (idx, component) in normalized_components.iter().enumerate() {
        scoped_path.push(component);

        let Some(metadata) = metadata_or_none(&scoped_path)? else {
            for remaining in normalized_components.iter().skip(idx + 1) {
                scoped_path.push(remaining);
            }
            return Ok(scoped_path);
        };

        reject_symlink(&display_relative_path(root, &scoped_path), &metadata)?;
        if idx + 1 < normalized_components.len() && !metadata.is_dir() {
            return Err(MemoriesError::invalid_path(
                raw,
                "traverses through a non-directory path component",
            ));
        }
    }

    Ok(scoped_path)
}

fn is_excluded_components(components: &[&std::ffi::OsStr], exclude_skysight: bool) -> bool {
    if components.len() == 1 && components[0].to_string_lossy().eq_ignore_ascii_case("xcrun_db") {
        return true;
    }
    if exclude_skysight
        && components.len() >= 2
        && components[0].to_string_lossy().eq_ignore_ascii_case("extensions")
        && components[1].to_string_lossy().eq_ignore_ascii_case("skysight")
    {
        return true;
    }
    false
}

pub fn metadata_or_none(path: &Path) -> Result<Option<Metadata>, MemoriesError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn read_sorted_dir_entries(dir_path: &Path) -> Result<Vec<(PathBuf, FileType)>, MemoriesError> {
    let dir = match std::fs::read_dir(dir_path) {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };

    let mut entries = Vec::new();
    for item in dir {
        let entry = match item {
            Ok(e) => e,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        entries.push((entry.path(), file_type));
    }
    entries.sort_by(|(l, _), (r, _)| l.cmp(r));
    Ok(entries)
}

pub fn reject_symlink(path: &str, metadata: &Metadata) -> Result<(), MemoriesError> {
    if metadata.file_type().is_symlink() {
        return Err(MemoriesError::invalid_path(path, "must not be a symlink"));
    }
    Ok(())
}

pub fn is_hidden_path(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

pub fn is_excluded_path(root: &Path, path: &Path, exclude_skysight: bool) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let comps: Vec<&std::ffi::OsStr> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    is_excluded_components(&comps, exclude_skysight)
}

pub fn display_relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .filter(|component| !component.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Checks whether `candidate` resolves inside (or equal to) `parent` so cache/temp writes
/// can never land inside `$CODEX_HOME`.
pub fn path_is_inside(candidate: &Path, parent: &Path) -> bool {
    let norm_parent = canonicalize_best_effort(parent);
    let norm_cand = canonicalize_best_effort(candidate);
    norm_cand == norm_parent || norm_cand.starts_with(&norm_parent)
}

/// Lexically normalizes `.` and `..` components, then canonicalizes the deepest existing
/// ancestor so nonexistent paths containing `..` (e.g. `<home>/missing/../.codex/cache`)
/// resolve accurately to `<home>/.codex/cache`.
pub fn canonicalize_best_effort(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let lexical = lexical_normalize(&abs);
    if let Ok(c) = std::fs::canonicalize(&lexical) {
        return c;
    }
    let mut tail = Vec::new();
    let mut cur = lexical.as_path();
    loop {
        if let Ok(c) = std::fs::canonicalize(cur) {
            let mut out = c;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return lexical_normalize(&out);
        }
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        match cur.parent() {
            Some(p) if p != cur => cur = p,
            _ => return lexical,
        }
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}
