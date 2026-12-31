//! Fast `.gitignore`-aware workspace text search shared by `LocalBackend` and `yard-agent`.

use std::io::Read;
use std::path::Path;
use std::time::Instant;

use ignore::overrides::OverrideBuilder;
use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use yard_core::{SearchFileGroup, SearchMatch, SearchResponse};

use crate::files::{decode_text_bytes, normalize_eol};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MATCHES_PER_FILE: usize = 50;
const MAX_FILES_SCANNED: usize = 10_000;
const DEFAULT_MAX_RESULTS: usize = 500;
const PREVIEW_MAX_CHARS: usize = 200;

enum Matcher {
    LiteralExact(String),
    Regex(Regex),
}

impl Matcher {
    fn build(query: &str, case_sensitive: bool, use_regex: bool) -> Result<Self, String> {
        if use_regex {
            let re = RegexBuilder::new(query)
                .case_insensitive(!case_sensitive)
                .build()
                .map_err(|e| format!("invalid regex: {e}"))?;
            Ok(Self::Regex(re))
        } else if case_sensitive {
            Ok(Self::LiteralExact(query.to_owned()))
        } else {
            let re = RegexBuilder::new(&regex::escape(query))
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("invalid search pattern: {e}"))?;
            Ok(Self::Regex(re))
        }
    }

    fn find_first(&self, line: &str) -> Option<(usize, usize)> {
        match self {
            Self::LiteralExact(needle) => line.find(needle).map(|s| (s, s + needle.len())),
            Self::Regex(re) => re.find(line).map(|m| (m.start(), m.end())),
        }
    }
}

fn clamp_chars_left(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let skip = count - max_chars;
    let start = s.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
    format!("…{}", &s[start..])
}

fn clamp_chars_right(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let end = s.char_indices().nth(max_chars).map(|(i, _)| i).unwrap_or(s.len());
    format!("{}…", &s[..end])
}

fn build_match(line_no: usize, raw_line: &str, start: usize, end: usize) -> SearchMatch {
    let col = raw_line[..start].encode_utf16().count() + 1;
    let raw_before = &raw_line[..start];
    let hit_slice = &raw_line[start..end];
    let raw_after = &raw_line[end..];

    let trimmed_before = raw_before.trim_start();
    let before_budget = if hit_slice.chars().count() >= PREVIEW_MAX_CHARS / 2 {
        24
    } else {
        60
    };
    let after_budget = PREVIEW_MAX_CHARS.saturating_sub(hit_slice.chars().count() + before_budget);
    SearchMatch {
        line: line_no,
        col,
        before: clamp_chars_left(trimmed_before, before_budget),
        hit: clamp_chars_right(hit_slice, PREVIEW_MAX_CHARS),
        after: clamp_chars_right(raw_after.trim_end(), after_budget.max(40)),
    }
}

fn read_searchable_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len().min(MAX_FILE_BYTES) as usize);
    f.take(MAX_FILE_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let (decoded, _, _) = decode_text_bytes(&buf)?;
    let (normalized, _) = normalize_eol(&decoded);
    Some(normalized)
}

/// Search text files under `root`, honoring `.gitignore` / hidden rules and optional comma-separated globs.
pub fn search_local(
    root: &str,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
    include_glob: Option<&str>,
    max_results: Option<usize>,
) -> Result<SearchResponse, String> {
    let started = Instant::now();
    if query.is_empty() {
        return Ok(SearchResponse {
            query: String::new(),
            files: Vec::new(),
            total_matches: 0,
            files_scanned: 0,
            truncated: false,
            duration_ms: 0,
        });
    }
    let root_path = Path::new(root);
    if !root_path.is_dir() {
        return Err(format!("search root `{root}` is not a directory"));
    }

    let matcher = Matcher::build(query, case_sensitive, use_regex)?;
    let limit = max_results.unwrap_or(DEFAULT_MAX_RESULTS).clamp(1, 2000);

    let mut builder = WalkBuilder::new(root_path);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .require_git(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git");

    if let Some(raw_globs) = include_glob {
        let patterns: Vec<&str> = raw_globs
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !patterns.is_empty() {
            let mut ob = OverrideBuilder::new(root_path);
            for pat in patterns {
                ob.add(pat)
                    .map_err(|e| format!("invalid glob `{pat}`: {e}"))?;
            }
            let overrides = ob
                .build()
                .map_err(|e| format!("invalid glob override: {e}"))?;
            builder.overrides(overrides);
        }
    }

    let mut files = Vec::new();
    let mut total_matches = 0usize;
    let mut files_scanned = 0usize;
    let mut truncated = false;

    for result in builder.build() {
        let Ok(entry) = result else {
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        if files_scanned >= MAX_FILES_SCANNED {
            truncated = true;
            break;
        }
        files_scanned += 1;

        let path = entry.path();
        let Some(text) = read_searchable_text(path) else {
            continue;
        };

        let mut file_matches = Vec::new();
        for (idx, line) in text.split('\n').enumerate() {
            if let Some((start, end)) = matcher.find_first(line) {
                if start == end {
                    continue;
                }
                file_matches.push(build_match(idx + 1, line, start, end));
                total_matches += 1;
                if total_matches >= limit {
                    truncated = true;
                    break;
                }
                if file_matches.len() >= MAX_MATCHES_PER_FILE {
                    truncated = true;
                    break;
                }
            }
        }
        if !file_matches.is_empty() {
            let rel = path
                .strip_prefix(root_path)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push(SearchFileGroup {
                path: rel,
                matches: file_matches,
            });
        }
        if total_matches >= limit {
            break;
        }
    }

    Ok(SearchResponse {
        query: query.to_owned(),
        files,
        total_matches,
        files_scanned,
        truncated,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Returns 0-based line indices in `content` matching `query` (bounded by `max_hits`).
/// Invalid regex queries silently return an empty list so live UI overlays stay calm.
pub fn match_line_indices(
    content: &str,
    query: &str,
    case_sensitive: bool,
    is_regex: bool,
    max_hits: usize,
) -> Vec<usize> {
    if content.is_empty() || query.is_empty() || max_hits == 0 {
        return Vec::new();
    }
    let matcher = if is_regex {
        let Ok(re) = RegexBuilder::new(query)
            .case_insensitive(!case_sensitive)
            .build()
        else {
            return Vec::new();
        };
        Matcher::Regex(re)
    } else if case_sensitive {
        Matcher::LiteralExact(query.to_owned())
    } else {
        let Ok(re) = RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
        else {
            return Vec::new();
        };
        Matcher::Regex(re)
    };
    let mut hits = Vec::new();
    for (idx, line) in content.split('\n').enumerate() {
        let matched = match &matcher {
            Matcher::LiteralExact(needle) => line.contains(needle.as_str()),
            Matcher::Regex(re) => re.is_match(line),
        };
        if matched {
            hits.push(idx);
            if hits.len() >= max_hits {
                break;
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::GBK;
    use std::path::PathBuf;

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("neo_yard_search_{name}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn honors_gitignore_case_regex_glob_gbk_and_skips_binary() {
        let dir = make_temp_dir("basic");
        std::fs::write(dir.join(".gitignore"), "ignored_dir/\n*.log\n").unwrap();
        std::fs::create_dir_all(dir.join("ignored_dir")).unwrap();
        std::fs::write(dir.join("ignored_dir").join("secret.rs"), "needle_here\n").unwrap();
        std::fs::write(dir.join("debug.log"), "needle_here\n").unwrap();
        std::fs::write(dir.join("bin.dat"), [b'n', b'e', b'e', b'd', 0x00, 0x01]).unwrap();
        std::fs::write(
            dir.join("main.rs"),
            "fn main() {\n    let msg = \"Needle_Here\";\n}\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "prefix needle_here suffix\n").unwrap();
        let (gbk_bytes, _, err) = GBK.encode("注释 needle_here 中文\r\n");
        assert!(!err);
        std::fs::write(dir.join("legacy.txt"), gbk_bytes.as_ref()).unwrap();

        let res = search_local(dir.to_str().unwrap(), "needle_here", false, false, None, None)
            .unwrap();
        let paths: Vec<&str> = res.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["legacy.txt", "main.rs", "notes.txt"]);
        assert_eq!(res.files[1].matches[0].line, 2);
        assert_eq!(res.files[1].matches[0].hit, "Needle_Here");
        assert_eq!(res.files[0].matches[0].before, "注释 ");

        let cs = search_local(dir.to_str().unwrap(), "Needle_Here", true, false, None, None)
            .unwrap();
        assert_eq!(cs.files.len(), 1);
        assert_eq!(cs.files[0].path, "main.rs");

        let rx = search_local(
            dir.to_str().unwrap(),
            r"fn\s+main",
            false,
            true,
            Some("*.rs"),
            None,
        )
        .unwrap();
        assert_eq!(rx.files.len(), 1);
        assert_eq!(rx.files[0].path, "main.rs");

        assert!(search_local(dir.to_str().unwrap(), "[unclosed", false, true, None, None).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
