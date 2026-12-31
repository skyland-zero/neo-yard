//! Unified zero-allocation file-format classification, language labels, and encoding presets
//! shared by the file tree, tab bar, status bar, editor, Hex, CSV, HTML, and PDF views.

/// Generic Preview/Source view toggle used by CSV/TSV tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileViewMode {
    #[default]
    Preview,
    Source,
}

/// Viewer mode for paginated Hex / large-file tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChunkViewMode {
    #[default]
    Hex,
    Text,
}

/// Borrowed file base name (ignoring directory prefixes), zero heap allocation.
#[inline]
pub fn file_base(path_or_name: &str) -> &str {
    path_or_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

/// Borrowed extension slice without the leading dot, zero heap allocation.
#[inline]
pub fn file_ext(path_or_name: &str) -> Option<&str> {
    let base = file_base(path_or_name);
    let (_, ext) = base.rsplit_once('.')?;
    if ext.is_empty() { None } else { Some(ext) }
}

#[inline]
fn eq_any_ci(s: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| s.eq_ignore_ascii_case(c))
}

#[inline]
fn ext_is(path_or_name: &str, candidates: &[&str]) -> bool {
    file_ext(path_or_name).is_some_and(|e| eq_any_ci(e, candidates))
}

#[inline]
pub fn is_csv_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["csv"])
}

#[inline]
pub fn is_tsv_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["tsv"])
}

#[inline]
pub fn is_tabular_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["csv", "tsv"])
}

#[inline]
pub fn is_html_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["html", "htm"])
}

#[inline]
pub fn is_pdf_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["pdf"])
}

#[inline]
pub fn is_log_path(path_or_name: &str) -> bool {
    ext_is(path_or_name, &["log"])
}

/// Known binary file extensions opened directly in the read-only Hex viewer (skipping text decode).
pub fn is_hex_binary_ext(path_or_name: &str) -> bool {
    ext_is(
        path_or_name,
        &[
            "bin", "exe", "dll", "so", "dylib", "a", "lib", "obj", "o", "pdb", "wasm", "class",
            "pyc", "pyo", "dat", "db", "sqlite", "sqlite3", "parquet", "arrow", "feather", "npy",
            "npz", "onnx", "pt", "pth", "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z",
            "rar", "jar", "ttf", "otf", "woff", "woff2", "eot", "mp3", "wav", "ogg", "flac",
            "m4a", "aac", "mp4", "webm", "mov", "mkv", "avi", "glb", "gltf", "stl", "fbx", "doc",
            "docx", "xls", "xlsx", "ppt", "pptx",
        ],
    )
}

/// High-level visual category for file-tree and tab icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconCategory {
    Code,
    Rust,
    Config,
    Markdown,
    Image,
    Table,
    Web,
    Pdf,
    Archive,
    Media,
    Binary,
    Text,
}

pub fn file_icon_category(path_or_name: &str) -> FileIconCategory {
    let base = file_base(path_or_name);
    if eq_any_ci(
        base,
        &[
            "makefile",
            "dockerfile",
            "justfile",
            "cmakelists.txt",
            "jenkinsfile",
            "vagrantfile",
        ],
    ) {
        return FileIconCategory::Code;
    }
    if base.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(".env"))
        || eq_any_ci(
            base,
            &[
                ".gitignore",
                ".gitattributes",
                ".editorconfig",
                ".prettierrc",
                ".eslintrc",
            ],
        )
    {
        return FileIconCategory::Config;
    }
    if crate::state::image::is_image_path(path_or_name) {
        return FileIconCategory::Image;
    }
    let Some(ext) = file_ext(path_or_name) else {
        return FileIconCategory::Text;
    };
    if ext.eq_ignore_ascii_case("rs") {
        FileIconCategory::Rust
    } else if eq_any_ci(ext, &["md", "markdown", "mdx"]) {
        FileIconCategory::Markdown
    } else if ext.eq_ignore_ascii_case("pdf") {
        FileIconCategory::Pdf
    } else if eq_any_ci(ext, &["csv", "tsv", "xlsx", "xls", "parquet"]) {
        FileIconCategory::Table
    } else if eq_any_ci(ext, &["html", "htm", "xml", "vue", "svelte", "astro"]) {
        FileIconCategory::Web
    } else if eq_any_ci(
        ext,
        &[
            "json",
            "jsonc",
            "json5",
            "yaml",
            "yml",
            "toml",
            "ini",
            "cfg",
            "conf",
            "env",
            "lock",
            "properties",
        ],
    ) {
        FileIconCategory::Config
    } else if eq_any_ci(
        ext,
        &[
            "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "jar",
        ],
    ) {
        FileIconCategory::Archive
    } else if eq_any_ci(
        ext,
        &[
            "mp3", "wav", "ogg", "flac", "m4a", "aac", "mp4", "webm", "mov", "mkv", "avi",
        ],
    ) {
        FileIconCategory::Media
    } else if eq_any_ci(
        ext,
        &[
            "bin", "exe", "dll", "so", "dylib", "a", "lib", "obj", "o", "pdb", "wasm", "class",
            "pyc", "dat", "db", "sqlite", "sqlite3", "ttf", "otf", "woff", "woff2", "glb", "stl",
        ],
    ) {
        FileIconCategory::Binary
    } else if eq_any_ci(
        ext,
        &[
            "ts", "tsx", "js", "jsx", "mjs", "cjs", "go", "py", "pyi", "c", "h", "cpp", "cc",
            "hpp", "hh", "cs", "java", "kt", "kts", "swift", "zig", "rb", "php", "lua", "sh",
            "bash", "zsh", "fish", "ps1", "psm1", "sql", "css", "scss", "sass", "less", "dart",
            "scala", "ex", "exs", "hs", "jl", "erl", "clj", "ml", "fs", "nix", "proto", "tf",
            "tfvars", "graphql", "gql", "cmake", "r", "pl", "bat", "cmd", "prisma", "sol", "wgsl",
            "glsl",
        ],
    ) {
        FileIconCategory::Code
    } else {
        FileIconCategory::Text
    }
}

/// Human-readable language label shown in the status bar (matching VS Code naming).
pub fn language_label_for_path(path_or_name: &str) -> &'static str {
    let base = file_base(path_or_name);
    if base.eq_ignore_ascii_case("dockerfile")
        || base.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("dockerfile."))
    {
        return "Dockerfile";
    }
    if eq_any_ci(base, &["makefile", "gnumakefile"]) {
        return "Makefile";
    }
    if base.eq_ignore_ascii_case("cmakelists.txt") {
        return "CMake";
    }
    if base.eq_ignore_ascii_case("justfile") {
        return "Justfile";
    }
    if base.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(".env")) {
        return "Dotenv";
    }
    let Some(ext) = file_ext(path_or_name) else {
        return "Plain Text";
    };
    let mut buf = [0u8; 16];
    if ext.len() > buf.len() {
        return "Plain Text";
    }
    for (i, b) in ext.bytes().enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    match std::str::from_utf8(&buf[..ext.len()]).unwrap_or("") {
        "rs" => "Rust",
        "ts" => "TypeScript",
        "tsx" => "TSX",
        "js" | "mjs" | "cjs" => "JavaScript",
        "jsx" => "JSX",
        "json" => "JSON",
        "jsonc" => "JSONC",
        "json5" => "JSON5",
        "py" | "pyi" => "Python",
        "go" => "Go",
        "c" | "h" => "C",
        "cpp" | "cc" | "hpp" | "hh" | "cxx" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "m" => "Objective-C",
        "mm" => "Objective-C++",
        "rb" => "Ruby",
        "php" => "PHP",
        "lua" => "Lua",
        "sh" | "bash" | "zsh" => "Shell",
        "fish" => "Fish",
        "ps1" | "psm1" | "psd1" => "PowerShell",
        "bat" | "cmd" => "Batch",
        "sql" => "SQL",
        "html" | "htm" => "HTML",
        "xml" | "svg" => "XML",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "css" => "CSS",
        "scss" => "SCSS",
        "sass" => "Sass",
        "less" => "Less",
        "md" | "markdown" => "Markdown",
        "mdx" => "MDX",
        "tex" | "sty" => "LaTeX",
        "bib" => "BibTeX",
        "yaml" | "yml" => "YAML",
        "toml" => "TOML",
        "ini" | "cfg" | "conf" => "INI",
        "dart" => "Dart",
        "scala" => "Scala",
        "ex" | "exs" => "Elixir",
        "hs" => "Haskell",
        "zig" => "Zig",
        "graphql" | "gql" => "GraphQL",
        "diff" | "patch" => "Diff",
        "pl" | "pm" => "Perl",
        "r" => "R",
        "jl" => "Julia",
        "erl" | "hrl" => "Erlang",
        "clj" | "cljs" | "edn" => "Clojure",
        "ml" | "mli" => "OCaml",
        "fs" | "fsi" | "fsx" => "F#",
        "nix" => "Nix",
        "proto" => "Protobuf",
        "tf" | "tfvars" | "hcl" => "Terraform",
        "cmake" => "CMake",
        "csv" => "CSV",
        "tsv" => "TSV",
        "log" => "Log",
        "txt" => "Plain Text",
        _ => "Plain Text",
    }
}

/// Language choices offered in the status-bar Language Picker (`(display_label, nsh_lang_hint)`).
pub const SUPPORTED_LANGUAGES: &[(&str, &str)] = &[
    ("Plain Text", "txt"),
    ("Rust", "rust"),
    ("TypeScript", "typescript"),
    ("TSX", "tsx"),
    ("JavaScript", "javascript"),
    ("JSX", "jsx"),
    ("JSON", "json"),
    ("Python", "python"),
    ("Go", "go"),
    ("C", "c"),
    ("C++", "cpp"),
    ("C#", "csharp"),
    ("Java", "java"),
    ("Kotlin", "kotlin"),
    ("Swift", "swift"),
    ("Zig", "zig"),
    ("Ruby", "ruby"),
    ("PHP", "php"),
    ("Lua", "lua"),
    ("Shell", "shell"),
    ("PowerShell", "powershell"),
    ("SQL", "sql"),
    ("HTML", "html"),
    ("XML", "xml"),
    ("Vue", "vue"),
    ("Svelte", "svelte"),
    ("CSS", "css"),
    ("SCSS", "scss"),
    ("Markdown", "markdown"),
    ("YAML", "yaml"),
    ("TOML", "toml"),
    ("INI", "ini"),
    ("Dockerfile", "dockerfile"),
    ("Makefile", "makefile"),
    ("CMake", "cmake"),
    ("GraphQL", "graphql"),
    ("Protobuf", "proto"),
    ("Terraform", "terraform"),
    ("Diff", "diff"),
    ("LaTeX", "latex"),
];

/// Encoding choices offered in the status-bar Encoding Picker (`(label, encoding_id, bom)`).
pub const SUPPORTED_ENCODINGS: &[(&str, &str, bool)] = &[
    ("UTF-8", "UTF-8", false),
    ("UTF-8 with BOM", "UTF-8", true),
    ("UTF-16LE", "UTF-16LE", true),
    ("UTF-16BE", "UTF-16BE", true),
    ("GB18030", "GB18030", false),
    ("GBK", "GBK", false),
    ("Big5", "Big5", false),
    ("Shift_JIS", "Shift_JIS", false),
    ("EUC-KR", "EUC-KR", false),
    ("windows-1252", "windows-1252", false),
    ("ISO-8859-1", "ISO-8859-1", false),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_languages_and_categories() {
        assert_eq!(language_label_for_path("src/main.rs"), "Rust");
        assert_eq!(language_label_for_path("/repo/Dockerfile"), "Dockerfile");
        assert_eq!(language_label_for_path("app.TSX"), "TSX");
        assert_eq!(language_label_for_path("notes.md"), "Markdown");
        assert_eq!(language_label_for_path("data.csv"), "CSV");
        assert_eq!(language_label_for_path("unknown.xyz"), "Plain Text");
        assert!(is_tabular_path("metrics.tsv"));
        assert!(is_html_path("index.htm"));
        assert!(is_pdf_path("spec.PDF"));
        assert!(is_hex_binary_ext("module.wasm"));
        assert!(!is_hex_binary_ext("src/lib.rs"));
        assert_eq!(file_icon_category("Cargo.toml"), FileIconCategory::Config);
        assert_eq!(file_icon_category("archive.tar.gz"), FileIconCategory::Archive);
        assert_eq!(file_icon_category("clip.mp4"), FileIconCategory::Media);
        // Multi-byte names must not slice mid-character ("生" starts at byte 3).
        assert_eq!(language_label_for_path("生产环境.md"), "Markdown");
        assert_eq!(file_icon_category("生产环境.md"), FileIconCategory::Markdown);
        assert_eq!(language_label_for_path(".env"), "Dotenv");
    }
}
