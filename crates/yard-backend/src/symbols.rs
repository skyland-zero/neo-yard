//! Lightweight, zero-resident-memory symbol outline and definition/implementation
//! classifier running in native Rust (`regex` + `OnceLock`).
//!
//! Avoids copying large editor buffers through QuickJS for regex scans while
//! returning exact 1-based line and UTF-16 column positions expected by NSH `Editor`.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

const MAX_OUTLINE: usize = 500;
const MAX_LOCAL_HITS: usize = 80;
const MAX_PREVIEW_CHARS: usize = 140;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Fn,
    Struct,
    Enum,
    Trait,
    Impl,
    Interface,
    Type,
    Class,
    Const,
    Mod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: SymbolKind,
    /// 1-based line number.
    pub line: usize,
    /// 1-based UTF-16 column number.
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JumpRole {
    Def,
    Impl,
    Ref,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpCandidate {
    /// Root-relative path (or full path when outside workspace root).
    pub path: String,
    /// 1-based line number.
    pub line: usize,
    /// 1-based UTF-16 column number.
    pub col: usize,
    pub role: JumpRole,
    pub preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_file: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchHitMatch {
    pub line: usize,
    pub col: usize,
    pub before: String,
    pub hit: String,
    pub after: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchHitFile {
    pub path: String,
    pub matches: Vec<SearchHitMatch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangFamily {
    Rust,
    Ts,
    Go,
    Py,
    Zig,
    C,
    Jvm,
    Markdown,
    Json,
    Yaml,
    Toml,
    Html,
    Css,
    Shell,
    Ruby,
    Php,
    Sql,
    Generic,
}

fn lang_family(path_or_name: Option<&str>) -> LangFamily {
    let Some(s) = path_or_name else {
        return LangFamily::Generic;
    };
    let low = s.to_ascii_lowercase();
    if low.ends_with(".rs") {
        LangFamily::Rust
    } else if low.ends_with(".ts")
        || low.ends_with(".tsx")
        || low.ends_with(".js")
        || low.ends_with(".jsx")
        || low.ends_with(".mjs")
        || low.ends_with(".cjs")
        || low.ends_with(".vue")
        || low.ends_with(".svelte")
    {
        LangFamily::Ts
    } else if low.ends_with(".go") {
        LangFamily::Go
    } else if low.ends_with(".py") || low.ends_with(".pyi") {
        LangFamily::Py
    } else if low.ends_with(".zig") {
        LangFamily::Zig
    } else if low.ends_with(".c")
        || low.ends_with(".h")
        || low.ends_with(".cpp")
        || low.ends_with(".hpp")
        || low.ends_with(".cc")
        || low.ends_with(".hh")
    {
        LangFamily::C
    } else if low.ends_with(".java") || low.ends_with(".kt") || low.ends_with(".cs") {
        LangFamily::Jvm
    } else if low.ends_with(".md") || low.ends_with(".markdown") || low.ends_with(".mdx") {
        LangFamily::Markdown
    } else if low.ends_with(".json") || low.ends_with(".jsonc") || low.ends_with(".json5") {
        LangFamily::Json
    } else if low.ends_with(".yaml") || low.ends_with(".yml") {
        LangFamily::Yaml
    } else if low.ends_with(".toml") || low.ends_with(".ini") || low.ends_with(".cfg") {
        LangFamily::Toml
    } else if low.ends_with(".html") || low.ends_with(".htm") || low.ends_with(".xml") || low.ends_with(".svg") {
        LangFamily::Html
    } else if low.ends_with(".css") || low.ends_with(".scss") || low.ends_with(".sass") || low.ends_with(".less") {
        LangFamily::Css
    } else if low.ends_with(".sh")
        || low.ends_with(".bash")
        || low.ends_with(".zsh")
        || low.ends_with(".fish")
        || low.ends_with(".ps1")
        || low.ends_with(".psm1")
    {
        LangFamily::Shell
    } else if low.ends_with(".rb") {
        LangFamily::Ruby
    } else if low.ends_with(".php") {
        LangFamily::Php
    } else if low.ends_with(".sql") {
        LangFamily::Sql
    } else {
        LangFamily::Generic
    }
}

fn is_comment_line(trimmed: &str, family: LangFamily) -> bool {
    if family == LangFamily::Markdown {
        return false;
    }
    if family == LangFamily::Css && trimmed.starts_with('#') {
        return false;
    }
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
        || trimmed.starts_with("--")
        || trimmed.starts_with("<!--")
}

struct OutlineRule {
    re: Regex,
    kind: SymbolKind,
}

fn compile_rules(spec: &[(&str, SymbolKind)]) -> Vec<OutlineRule> {
    spec.iter()
        .map(|(pat, kind)| OutlineRule {
            re: Regex::new(pat).expect("valid outline regex"),
            kind: *kind,
        })
        .collect()
}

fn rules_for(family: LangFamily) -> &'static [OutlineRule] {
    match family {
        LangFamily::Rust => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_]\w*)"#, SymbolKind::Fn),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_]\w*)", SymbolKind::Struct),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_]\w*)", SymbolKind::Enum),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)", SymbolKind::Trait),
                    (r"^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+([A-Za-z_][\w:<>]*\s+for\s+[A-Za-z_][\w:]*|[A-Za-z_][\w:]*)", SymbolKind::Impl),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Za-z_]\w*)", SymbolKind::Type),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+([A-Za-z_]\w*)", SymbolKind::Const),
                    (r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)", SymbolKind::Mod),
                ])
            })
        }
        LangFamily::Ts => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\*?\s+([A-Za-z_$][\w$]*)", SymbolKind::Fn),
                    (r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)", SymbolKind::Class),
                    (r"^\s*(?:export\s+)?interface\s+([A-Za-z_$][\w$]*)", SymbolKind::Interface),
                    (r"^\s*(?:export\s+)?type\s+([A-Za-z_$][\w$]*)\s*[=<]", SymbolKind::Type),
                    (r"^\s*(?:export\s+)?enum\s+([A-Za-z_$][\w$]*)", SymbolKind::Enum),
                    (r"^\s*export\s+(?:const|let)\s+([A-Za-z_$][\w$]*)\b", SymbolKind::Const),
                    (r"^\s*const\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>", SymbolKind::Fn),
                ])
            })
        }
        LangFamily::Go => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)\s*\(", SymbolKind::Fn),
                    (r"^\s*type\s+([A-Za-z_]\w*)\s+interface\b", SymbolKind::Interface),
                    (r"^\s*type\s+([A-Za-z_]\w*)\s+struct\b", SymbolKind::Struct),
                    (r"^\s*type\s+([A-Za-z_]\w*)\b", SymbolKind::Type),
                    (r"^\s*(?:const|var)\s+([A-Za-z_]\w*)\b", SymbolKind::Const),
                ])
            })
        }
        LangFamily::Py => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)\s*\(", SymbolKind::Fn),
                    (r"^\s*class\s+([A-Za-z_]\w*)\b", SymbolKind::Class),
                ])
            })
        }
        LangFamily::Zig => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:pub\s+)?(?:export\s+|inline\s+)?fn\s+([A-Za-z_]\w*)", SymbolKind::Fn),
                    (r"^\s*(?:pub\s+)?const\s+([A-Za-z_]\w*)\s*=\s*(?:packed\s+|extern\s+)?struct\b", SymbolKind::Struct),
                    (r"^\s*(?:pub\s+)?const\s+([A-Za-z_]\w*)\s*=\s*enum\b", SymbolKind::Enum),
                    (r"^\s*(?:pub\s+)?(?:const|var)\s+([A-Za-z_]\w*)\b", SymbolKind::Const),
                ])
            })
        }
        LangFamily::Jvm => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:public|private|protected|internal|static|final|abstract|open|override|\s)*class\s+([A-Za-z_]\w*)", SymbolKind::Class),
                    (r"^\s*(?:public|private|protected|internal|\s)*interface\s+([A-Za-z_]\w*)", SymbolKind::Interface),
                    (r"^\s*(?:public|private|protected|internal|\s)*enum\s+([A-Za-z_]\w*)", SymbolKind::Enum),
                    (r"^\s*(?:public|private|protected|internal|\s)*record\s+([A-Za-z_]\w*)", SymbolKind::Struct),
                    (r"^\s*(?:public|private|protected|internal|static|final|suspend|\s)*fun\s+([A-Za-z_]\w*)", SymbolKind::Fn),
                ])
            })
        }
        LangFamily::C => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:typedef\s+)?struct\s+([A-Za-z_]\w*)", SymbolKind::Struct),
                    (r"^\s*(?:typedef\s+)?enum\s+([A-Za-z_]\w*)", SymbolKind::Enum),
                    (r"^\s*(?:template<[^>]*>\s*)?class\s+([A-Za-z_]\w*)", SymbolKind::Class),
                    (r"^\s*namespace\s+([A-Za-z_]\w*)", SymbolKind::Mod),
                ])
            })
        }
        LangFamily::Markdown => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^(#{1,6}\s+.+?)\s*#*\s*$", SymbolKind::Mod),
                ])
            })
        }
        LangFamily::Json => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r#"^\s{0,2}"([^"]+)"\s*:\s*[\[{]"#, SymbolKind::Struct),
                    (r#"^\s{0,2}"([^"]+)"\s*:"#, SymbolKind::Const),
                ])
            })
        }
        LangFamily::Yaml => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^([A-Za-z0-9_.\-]+)\s*:", SymbolKind::Struct),
                    (r"^  ([A-Za-z0-9_.\-]+)\s*:\s*(?:\S.*)?$", SymbolKind::Const),
                ])
            })
        }
        LangFamily::Toml => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*\[\[([^\]]+)\]\]", SymbolKind::Struct),
                    (r"^\s*\[([^\]]+)\]", SymbolKind::Mod),
                    (r"^\s*([A-Za-z0-9_.\-]+)\s*=", SymbolKind::Const),
                ])
            })
        }
        LangFamily::Html => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r#"<(?:[A-Za-z][\w\-]*)[^>]*\bid=["']([^"']+)["']"#, SymbolKind::Struct),
                    (r"<(header|main|nav|section|article|aside|footer|form)\b", SymbolKind::Mod),
                ])
            })
        }
        LangFamily::Css => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(@(?:media|keyframes|layer|supports)\s+[^{]+?)\s*\{", SymbolKind::Mod),
                    (r"^\s*([.#]?[A-Za-z_*][^{};,]{0,60}?)\s*\{", SymbolKind::Class),
                ])
            })
        }
        LangFamily::Shell => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"(?i)^\s*function\s+([A-Za-z_][\w\-]*)", SymbolKind::Fn),
                    (r"^\s*([A-Za-z_][\w\-]*)\s*\(\s*\)\s*\{?", SymbolKind::Fn),
                ])
            })
        }
        LangFamily::Ruby => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*module\s+([A-Za-z_]\w*(?:::\w+)*)", SymbolKind::Mod),
                    (r"^\s*class\s+([A-Za-z_]\w*(?:::\w+)*)", SymbolKind::Class),
                    (r"^\s*def\s+(?:self\.)?([A-Za-z_]\w*[!?=]?)", SymbolKind::Fn),
                ])
            })
        }
        LangFamily::Php => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*namespace\s+([A-Za-z_][\w\\]*)", SymbolKind::Mod),
                    (r"^\s*(?:abstract\s+|final\s+)?class\s+([A-Za-z_]\w*)", SymbolKind::Class),
                    (r"^\s*interface\s+([A-Za-z_]\w*)", SymbolKind::Interface),
                    (r"^\s*trait\s+([A-Za-z_]\w*)", SymbolKind::Trait),
                    (r"^\s*(?:public|private|protected|static|final|\s)*function\s+([A-Za-z_]\w*)", SymbolKind::Fn),
                ])
            })
        }
        LangFamily::Sql => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r#"(?i)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(?:TEMP(?:ORARY)?\s+)?(?:TABLE|VIEW|INDEX|UNIQUE\s+INDEX|FUNCTION|PROCEDURE|TRIGGER)\s+(?:IF\s+NOT\s+EXISTS\s+)?([A-Za-z_][\w."`\[\]]*)"#, SymbolKind::Struct),
                ])
            })
        }
        LangFamily::Generic => {
            static R: OnceLock<Vec<OutlineRule>> = OnceLock::new();
            R.get_or_init(|| {
                compile_rules(&[
                    (r"^\s*(?:export\s+)?(?:pub\s+)?(?:async\s+)?(?:fn|function|def|func)\s+([A-Za-z_]\w*)", SymbolKind::Fn),
                    (r"^\s*(?:export\s+)?(?:pub\s+)?(?:class|struct|interface|trait|enum)\s+([A-Za-z_]\w*)", SymbolKind::Class),
                ])
            })
        }
    }
}

fn utf16_col_1based(line: &str, byte_offset: usize) -> usize {
    line[..byte_offset.min(line.len())].encode_utf16().count() + 1
}

fn is_word_unit(u: u16) -> bool {
    matches!(u, 0x30..=0x39 | 0x41..=0x5A | 0x61..=0x7A | 0x5F | 0x24)
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// Extract lightweight document symbols for the sidebar Outline and symbol picker.
pub fn extract_outline(content: &str, path_or_name: Option<&str>) -> Vec<OutlineSymbol> {
    if content.is_empty() {
        return Vec::new();
    }
    let family = lang_family(path_or_name);
    let rules = rules_for(family);
    let mut out = Vec::new();
    let mut in_md_fence = false;
    for (i, line) in content.split('\n').enumerate() {
        if out.len() >= MAX_OUTLINE {
            break;
        }
        let trimmed = line.trim();
        if family == LangFamily::Markdown
            && (trimmed.starts_with("```") || trimmed.starts_with("~~~"))
        {
            in_md_fence = !in_md_fence;
            continue;
        }
        if in_md_fence || trimmed.is_empty() || is_comment_line(trimmed, family) {
            continue;
        }
        for rule in rules {
            let Some(caps) = rule.re.captures(line) else {
                continue;
            };
            let Some(m) = caps.get(1) else {
                continue;
            };
            let raw_name = m.as_str().trim();
            if raw_name.is_empty()
                || matches!(raw_name, "if" | "for" | "while" | "switch" | "return")
            {
                continue;
            }
            out.push(OutlineSymbol {
                name: raw_name.to_owned(),
                kind: rule.kind,
                line: i + 1,
                col: utf16_col_1based(line, m.start()),
            });
            break;
        }
    }
    out
}

/// Extract the identifier at 1-based `(line, utf16_col)` inside normalized `\n` text.
pub fn extract_word_at(content: &str, line1: usize, col1: usize) -> String {
    if content.is_empty() || line1 == 0 {
        return String::new();
    }
    let Some(line) = content.split('\n').nth(line1 - 1) else {
        return String::new();
    };
    let units: Vec<u16> = line.encode_utf16().collect();
    if units.is_empty() {
        return String::new();
    }
    let mut idx = col1.saturating_sub(1).min(units.len());
    if idx == units.len() && idx > 0 {
        idx -= 1;
    }
    if !is_word_unit(units[idx]) && idx > 0 && is_word_unit(units[idx - 1]) {
        idx -= 1;
    }
    if !is_word_unit(units[idx]) {
        return String::new();
    }
    let mut start = idx;
    let mut end = idx + 1;
    while start > 0 && is_word_unit(units[start - 1]) {
        start -= 1;
    }
    while end < units.len() && is_word_unit(units[end]) {
        end += 1;
    }
    let word = String::from_utf16_lossy(&units[start..end]);
    if word.bytes().all(|b| b.is_ascii_digit()) {
        String::new()
    } else {
        word
    }
}

/// Slice a 0-based UTF-16 range (`EditorDefinitionRequest.range`) from normalized `\n` text.
pub fn slice_symbol_from_range(
    content: &str,
    start_line0: usize,
    start_col0: usize,
    end_line0: usize,
    end_col0: usize,
) -> String {
    if content.is_empty() || start_line0 != end_line0 {
        return String::new();
    }
    let Some(line) = content.split('\n').nth(start_line0) else {
        return String::new();
    };
    let units: Vec<u16> = line.encode_utf16().collect();
    let s = start_col0.min(units.len());
    let e = end_col0.min(units.len());
    if s < e {
        let raw = String::from_utf16_lossy(&units[s..e]);
        let trimmed = raw.trim();
        if is_ident(trimmed) {
            return trimmed.to_owned();
        }
    }
    extract_word_at(content, start_line0 + 1, start_col0 + 1)
}

/// Classify a line hit into `def` (definition), `impl` (implementation), or `ref` (reference).
pub fn classify_symbol_hit(line_text: &str, symbol: &str, file_path: Option<&str>) -> JumpRole {
    let trimmed = line_text.trim();
    let fam = lang_family(file_path);
    if trimmed.is_empty() || is_comment_line(trimmed, fam) {
        return JumpRole::Ref;
    }
    let sym = regex::escape(symbol);

    let matches_pat = |pat: String| Regex::new(&pat).is_ok_and(|re| re.is_match(trimmed));

    // 1. Implementation patterns first
    if matches!(fam, LangFamily::Rust | LangFamily::Generic)
        && (matches_pat(format!(r"\bimpl\b(?:<[^>]*>)?\s+(?:[A-Za-z_]\w*::)*{sym}\b"))
            || matches_pat(format!(r"\bimpl\b[^{{;]*\bfor\s+(?:[A-Za-z_]\w*::)*{sym}\b")))
    {
        return JumpRole::Impl;
    }
    if matches!(fam, LangFamily::Ts | LangFamily::Jvm | LangFamily::Generic)
        && (matches_pat(format!(r"\bimplements\b[^{{;]*\b{sym}\b"))
            || matches_pat(format!(r"\bextends\b[^{{;]*\b{sym}\b")))
    {
        return JumpRole::Impl;
    }
    if fam == LangFamily::Go && matches_pat(format!(r"^func\s*\([^)]*\*?\s*{sym}\b")) {
        return JumpRole::Impl;
    }

    // 2. Definition patterns
    let mut def_pats = Vec::new();
    if matches!(fam, LangFamily::Rust | LangFamily::Generic) {
        def_pats.push(format!(
            r"\b(?:fn|struct|enum|trait|type|const|static|mod)\s+{sym}\b"
        ));
        def_pats.push(format!(r"\bmacro_rules!\s*{sym}\b"));
    }
    if matches!(fam, LangFamily::Ts | LangFamily::Generic) {
        def_pats.push(format!(r"\bfunction\*?\s+{sym}\b"));
        def_pats.push(format!(r"\b(?:class|interface|type|enum)\s+{sym}\b"));
        def_pats.push(format!(
            r"\b(?:export\s+)?(?:const|let|var)\s+{sym}\s*(?::[^=]+)?="
        ));
    }
    if fam == LangFamily::Go {
        def_pats.push(format!(r"^func\s+(?:\([^)]*\)\s*)?{sym}\s*\("));
        def_pats.push(format!(r"^type\s+{sym}\b"));
        def_pats.push(format!(r"^(?:const|var)\s+{sym}\b"));
    }
    if fam == LangFamily::Py {
        def_pats.push(format!(r"\bdef\s+{sym}\s*\("));
        def_pats.push(format!(r"\bclass\s+{sym}\b"));
    }
    if fam == LangFamily::Zig {
        def_pats.push(format!(r"\bfn\s+{sym}\b"));
        def_pats.push(format!(r"\b(?:const|var)\s+{sym}\s*(?::[^=]+)?="));
    }
    if matches!(fam, LangFamily::C | LangFamily::Jvm) {
        def_pats.push(format!(
            r"\b(?:class|struct|interface|enum|record|namespace|fun)\s+{sym}\b"
        ));
    }
    for pat in def_pats {
        if matches_pat(pat) {
            return JumpRole::Def;
        }
    }
    JumpRole::Ref
}

/// Fast in-memory scan of the currently open editor buffer (includes unsaved edits).
pub fn find_symbol_in_text(content: &str, symbol: &str, display_path: &str) -> Vec<JumpCandidate> {
    if content.is_empty() || symbol.is_empty() {
        return Vec::new();
    }
    let Ok(re) = Regex::new(&build_symbol_search_regex(symbol)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, line) in content.split('\n').enumerate() {
        if out.len() >= MAX_LOCAL_HITS {
            break;
        }
        let Some(m) = re.find(line) else {
            continue;
        };
        out.push(JumpCandidate {
            path: display_path.to_owned(),
            line: i + 1,
            col: utf16_col_1based(line, m.start()),
            role: classify_symbol_hit(line, symbol, Some(display_path)),
            preview: truncate_chars(line.trim(), MAX_PREVIEW_CHARS),
            current_file: Some(true),
        });
    }
    out
}

/// Merge buffer hits and workspace search hits with deduping and `def -> impl -> ref` ranking.
pub fn merge_symbol_hits(
    local_hits: Vec<JumpCandidate>,
    remote_files: Vec<SearchHitFile>,
    symbol: &str,
    active_rel_path: Option<&str>,
) -> Vec<JumpCandidate> {
    let norm = |p: &str| {
        let s = p.replace('\\', "/");
        s.strip_prefix("./").unwrap_or(&s).to_owned()
    };
    let active_norm = active_rel_path.map(norm).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for h in local_hits {
        let key = format!("{}:{}", norm(&h.path), h.line);
        if seen.insert(key) {
            out.push(h);
        }
    }

    for file in remote_files {
        let rel_norm = norm(&file.path);
        let is_cur = !active_norm.is_empty() && rel_norm == active_norm;
        for m in file.matches {
            let key = format!("{rel_norm}:{}", m.line);
            if !seen.insert(key) {
                continue;
            }
            let combined = format!("{}{}{}", m.before, m.hit, m.after);
            let preview = truncate_chars(combined.trim(), MAX_PREVIEW_CHARS);
            out.push(JumpCandidate {
                path: file.path.clone(),
                line: m.line,
                col: m.col,
                role: classify_symbol_hit(&preview, symbol, Some(&file.path)),
                preview,
                current_file: Some(is_cur),
            });
        }
    }

    out.sort_by(|a, b| {
        a.role
            .cmp(&b.role)
            .then_with(|| {
                b.current_file
                    .unwrap_or(false)
                    .cmp(&a.current_file.unwrap_or(false))
            })
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    out
}

/// Build a word-boundary regex string suitable for `search_local` / `search_remote`.
pub fn build_symbol_search_regex(symbol: &str) -> String {
    format!(r"\b{}\b", regex::escape(symbol))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_rust_ts_go_py_symbols_with_utf16_cols() {
        let rs = "// fn ignored()\npub struct Foo {\n}\nimpl Bar for Foo {}\npub async fn hello() {}\n";
        let syms = extract_outline(rs, Some("lib.rs"));
        assert_eq!(syms.len(), 3);
        assert_eq!(syms[0].name, "Foo");
        assert_eq!(syms[0].kind, SymbolKind::Struct);
        assert_eq!(syms[1].kind, SymbolKind::Impl);
        assert_eq!(syms[2].name, "hello");
        assert_eq!(syms[2].kind, SymbolKind::Fn);

        let ts = "export const greet = (x: string) => x;\nexport interface Item { id: string }\n";
        let tsyms = extract_outline(ts, Some("app.tsx"));
        assert_eq!(tsyms.len(), 2);
        assert_eq!(tsyms[0].name, "greet");
        assert_eq!(tsyms[1].name, "Item");

        // CJK prefix ensures UTF-16 column matches Editor offsets.
        let line = "const s = \"你好\"; fn target_sym() {}";
        assert_eq!(extract_word_at(line, 1, 20), "target_sym");
        assert_eq!(slice_symbol_from_range(line, 0, 19, 0, 29), "target_sym");
    }

    #[test]
    fn classifies_and_merges_def_impl_ref_order() {
        assert_eq!(classify_symbol_hit("pub struct Widget {}", "Widget", Some("a.rs")), JumpRole::Def);
        assert_eq!(classify_symbol_hit("impl Display for Widget {}", "Widget", Some("a.rs")), JumpRole::Impl);
        assert_eq!(classify_symbol_hit("let w = Widget::new();", "Widget", Some("a.rs")), JumpRole::Ref);

        let local = find_symbol_in_text("let x = Foo::new();\n", "Foo", "src/a.rs");
        let remote = vec![SearchHitFile {
            path: "src\\b.rs".into(),
            matches: vec![
                SearchHitMatch { line: 10, col: 1, before: "impl ".into(), hit: "Foo".into(), after: " {}".into() },
                SearchHitMatch { line: 2, col: 12, before: "pub struct ".into(), hit: "Foo".into(), after: " {}".into() },
            ],
        }];
        let merged = merge_symbol_hits(local, remote, "Foo", Some("src/a.rs"));
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].role, JumpRole::Def);
        assert_eq!(merged[1].role, JumpRole::Impl);
        assert_eq!(merged[2].role, JumpRole::Ref);
    }

    #[test]
    fn extracts_outline_for_markdown_config_web_shell_and_sql() {
        let md = "# Title\n```sh\n# not a heading\n```\n## Section\n";
        let mds = extract_outline(md, Some("README.md"));
        assert_eq!(mds.len(), 2);
        assert_eq!(mds[0].name, "# Title");
        assert_eq!(mds[1].name, "## Section");

        let toml = "[package]\nname = \"app\"\n[[bin]]\n";
        let ts = extract_outline(toml, Some("Cargo.toml"));
        assert!(ts.iter().any(|s| s.name == "package"));
        assert!(ts.iter().any(|s| s.name == "bin"));

        let json = "{\n  \"name\": \"neo-yard\",\n  \"scripts\": {\n    \"dev\": \"nsh\"\n  }\n}";
        let js = extract_outline(json, Some("package.json"));
        assert!(js.iter().any(|s| s.name == "name"));
        assert!(js.iter().any(|s| s.name == "scripts"));

        let yaml = "name: ci\njobs:\n  build:\n    runs-on: ubuntu\n";
        let ys = extract_outline(yaml, Some("ci.yml"));
        assert!(ys.iter().any(|s| s.name == "name"));
        assert!(ys.iter().any(|s| s.name == "jobs"));

        let css = "@media (max-width: 600px) {\n}\n.card {\n  color: red;\n}\n";
        let cs = extract_outline(css, Some("app.css"));
        assert!(cs.iter().any(|s| s.name.contains("@media")));
        assert!(cs.iter().any(|s| s.name == ".card"));

        let sql = "CREATE TABLE IF NOT EXISTS users (\n  id INT\n);\n";
        let ss = extract_outline(sql, Some("schema.sql"));
        assert_eq!(ss.len(), 1);
        assert_eq!(ss[0].name, "users");

        let sh = "function deploy_app {\n  echo ok\n}\nbuild_all() {\n  echo hi\n}\n";
        let shs = extract_outline(sh, Some("deploy.sh"));
        assert_eq!(shs.len(), 2);
        assert_eq!(shs[0].name, "deploy_app");
        assert_eq!(shs[1].name, "build_all");

        let rb = "module Foo\n  class Bar\n    def run\n    end\n  end\nend\n";
        let rbs = extract_outline(rb, Some("app.rb"));
        assert_eq!(rbs.len(), 3);
    }
}
