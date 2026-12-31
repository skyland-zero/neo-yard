//! Embedded Catppuccin Mocha/Latte file and folder icons (MIT License).
//!
//! Upstream source: `catppuccin/vscode-icons` commit `b6915da9f6889b683a110aa747de96c2820a537d`.
//! License text is bundled at `assets/file-icons/LICENSE-catppuccin-icons`.
//!
//! Paired SVGs are compiled directly into the binary via `include_str!` (no runtime asset
//! copy or extra crate dependencies) and URL-encoded lazily once per `(id, is_dark)`.

use std::cell::RefCell;
use std::collections::HashMap;

use nsh_core::prelude::*;

use crate::state::file_types::file_base;
use crate::state::types::{AppearanceMode, FileIconStyle};
use crate::ui::icons::{IconName, icon};

macro_rules! define_file_icons {
    ($( $variant:ident => $stem:literal ),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum FileIconId {
            $( $variant, )*
        }

        impl FileIconId {
            #[cfg(test)]
            pub const ALL: &'static [Self] = &[ $( Self::$variant, )* ];

            pub fn svg(self, dark: bool) -> &'static str {
                if dark {
                    match self {
                        $( Self::$variant => include_str!(concat!("../../assets/file-icons/mocha/", $stem, ".svg")), )*
                    }
                } else {
                    match self {
                        $( Self::$variant => include_str!(concat!("../../assets/file-icons/latte/", $stem, ".svg")), )*
                    }
                }
            }
        }
    };
}

define_file_icons! {
    DefaultFile => "_file",
    DefaultFolder => "_folder",
    DefaultFolderOpen => "_folder_open",

    // Languages
    Rust => "rust",
    TypeScript => "typescript",
    TypeScriptReact => "typescript-react",
    TypeScriptDef => "typescript-def",
    TypeScriptTest => "typescript-test",
    TypeScriptConfig => "typescript-config",
    JavaScript => "javascript",
    JavaScriptReact => "javascript-react",
    JavaScriptTest => "javascript-test",
    JavaScriptConfig => "javascript-config",
    Python => "python",
    PythonCompiled => "python-compiled",
    Go => "go",
    GoMod => "go-mod",
    C => "c",
    CHeader => "c-header",
    Cpp => "cpp",
    CppHeader => "cpp-header",
    CSharp => "csharp",
    Java => "java",
    Kotlin => "kotlin",
    Swift => "swift",
    Zig => "zig",
    Ruby => "ruby",
    Php => "php",
    Lua => "lua",
    Perl => "perl",
    R => "r",
    Julia => "julia",
    Dart => "dart",
    Scala => "scala",
    Elixir => "elixir",
    Erlang => "erlang",
    Haskell => "haskell",
    Clojure => "clojure",
    OCaml => "ocaml",
    FSharp => "fsharp",
    Nix => "nix",
    Bash => "bash",
    PowerShell => "powershell",
    Batch => "batch",
    Latex => "latex",
    Typst => "typst",
    GraphQl => "graphql",
    Proto => "proto",
    Terraform => "terraform",
    Prisma => "prisma",
    Solidity => "solidity",
    Shader => "shader",
    WebAssembly => "web-assembly",
    Assembly => "assembly",

    // Web / Styling
    Html => "html",
    Css => "css",
    Sass => "sass",
    Less => "less",
    Vue => "vue",
    Svelte => "svelte",
    Astro => "astro",
    Xml => "xml",
    Svg => "svg",
    Tailwind => "tailwind",
    Vite => "vite",

    // Data / Config / Docs
    Json => "json",
    Yaml => "yaml",
    Toml => "toml",
    Properties => "properties",
    Config => "config",
    Env => "env",
    Lock => "lock",
    Diff => "diff",
    Log => "log",
    Markdown => "markdown",
    MarkdownMdx => "markdown-mdx",
    Text => "text",
    Readme => "readme",
    License => "license",
    Changelog => "changelog",
    Pdf => "pdf",
    Csv => "csv",
    MsExcel => "ms-excel",
    MsWord => "ms-word",
    MsPowerPoint => "ms-powerpoint",
    Jupyter => "jupyter",
    Mermaid => "mermaid",

    // Tooling / Package / VCS
    Cargo => "cargo",
    CargoLock => "cargo-lock",
    PackageJson => "package-json",
    Npm => "npm",
    NpmLock => "npm-lock",
    PnpmLock => "pnpm-lock",
    YarnLock => "yarn-lock",
    Bun => "bun",
    BunLock => "bun-lock",
    Docker => "docker",
    DockerCompose => "docker-compose",
    DockerIgnore => "docker-ignore",
    Makefile => "makefile",
    CMake => "cmake",
    Just => "just",
    Git => "git",
    Workflow => "workflow",
    EditorConfig => "editorconfig",
    Eslint => "eslint",
    Prettier => "prettier",
    Biome => "biome",
    Vitest => "vitest",
    Tauri => "tauri",
    Next => "next",
    Nuxt => "nuxt",

    // Media / Binary / Archives
    Image => "image",
    Audio => "audio",
    Video => "video",
    Zip => "zip",
    Binary => "binary",
    Exe => "exe",
    Lib => "lib",
    Database => "database",
    Font => "font",
    Key => "key",
    Model3d => "3d",

    // Common Folders (closed / open)
    FolderSrc => "folder_src",
    FolderSrcOpen => "folder_src_open",
    FolderDocs => "folder_docs",
    FolderDocsOpen => "folder_docs_open",
    FolderTests => "folder_tests",
    FolderTestsOpen => "folder_tests_open",
    FolderAssets => "folder_assets",
    FolderAssetsOpen => "folder_assets_open",
    FolderPublic => "folder_public",
    FolderPublicOpen => "folder_public_open",
    FolderComponents => "folder_components",
    FolderComponentsOpen => "folder_components_open",
    FolderViews => "folder_views",
    FolderViewsOpen => "folder_views_open",
    FolderScripts => "folder_scripts",
    FolderScriptsOpen => "folder_scripts_open",
    FolderNode => "folder_node",
    FolderNodeOpen => "folder_node_open",
    FolderDist => "folder_dist",
    FolderDistOpen => "folder_dist_open",
    FolderGit => "folder_git",
    FolderGitOpen => "folder_git_open",
    FolderGithub => "folder_github",
    FolderGithubOpen => "folder_github_open",
    FolderWorkflows => "folder_workflows",
    FolderWorkflowsOpen => "folder_workflows_open",
    FolderVscode => "folder_vscode",
    FolderVscodeOpen => "folder_vscode_open",
    FolderConfig => "folder_config",
    FolderConfigOpen => "folder_config_open",
    FolderImages => "folder_images",
    FolderImagesOpen => "folder_images_open",
    FolderPackages => "folder_packages",
    FolderPackagesOpen => "folder_packages_open",
    FolderUtils => "folder_utils",
    FolderUtilsOpen => "folder_utils_open",
    FolderLib => "folder_lib",
    FolderLibOpen => "folder_lib_open",
    FolderApp => "folder_app",
    FolderAppOpen => "folder_app_open",
    FolderStyles => "folder_styles",
    FolderStylesOpen => "folder_styles_open",
    FolderApi => "folder_api",
    FolderApiOpen => "folder_api_open",
    FolderDatabase => "folder_database",
    FolderDatabaseOpen => "folder_database_open",
    FolderTypes => "folder_types",
    FolderTypesOpen => "folder_types_open",
    FolderHooks => "folder_hooks",
    FolderHooksOpen => "folder_hooks_open",
    FolderLocales => "folder_locales",
    FolderLocalesOpen => "folder_locales_open",
    FolderThemes => "folder_themes",
    FolderThemesOpen => "folder_themes_open",
    FolderExamples => "folder_examples",
    FolderExamplesOpen => "folder_examples_open",
    FolderCargo => "folder_cargo",
    FolderCargoOpen => "folder_cargo_open",
    FolderDocker => "folder_docker",
    FolderDockerOpen => "folder_docker_open",
}

#[inline]
fn encode_svg_data_uri(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len() * 2 + 24);
    out.push_str("data:image/svg+xml,");
    for b in svg.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            b'\t' | b'\r' | b'\n' => out.push(' '),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

thread_local! {
    static FILE_ICON_URI_CACHE: RefCell<HashMap<(FileIconId, bool), SharedString>> =
        RefCell::new(HashMap::new());
}

pub fn file_icon_uri(id: FileIconId, dark: bool) -> SharedString {
    FILE_ICON_URI_CACHE.with(|cache| {
        if let Some(hit) = cache.borrow().get(&(id, dark)) {
            return hit.clone();
        }
        let encoded = SharedString::from(encode_svg_data_uri(id.svg(dark)));
        cache.borrow_mut().insert((id, dark), encoded.clone());
        encoded
    })
}

#[inline]
fn eq_ci(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[inline]
fn ends_ci(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

#[inline]
fn starts_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Zero-allocation file icon resolver (exact name → compound suffix → extension → fallback).
pub fn resolve_file_icon(path_or_name: &str) -> FileIconId {
    let base = file_base(path_or_name);
    if base.is_empty() {
        return FileIconId::DefaultFile;
    }

    // 1. Exact file names (case-insensitive)
    if eq_ci(base, "cargo.toml") || eq_ci(base, "cargo.config.toml") {
        return FileIconId::Cargo;
    }
    if eq_ci(base, "cargo.lock") {
        return FileIconId::CargoLock;
    }
    if eq_ci(base, "package.json") {
        return FileIconId::PackageJson;
    }
    if eq_ci(base, "package-lock.json") {
        return FileIconId::NpmLock;
    }
    if eq_ci(base, ".npmrc") || eq_ci(base, ".npmignore") {
        return FileIconId::Npm;
    }
    if eq_ci(base, "pnpm-lock.yaml") || eq_ci(base, "pnpm-workspace.yaml") {
        return FileIconId::PnpmLock;
    }
    if eq_ci(base, "yarn.lock") {
        return FileIconId::YarnLock;
    }
    if eq_ci(base, "bun.lock") || eq_ci(base, "bun.lockb") {
        return FileIconId::BunLock;
    }
    if eq_ci(base, "bunfig.toml") {
        return FileIconId::Bun;
    }
    if eq_ci(base, "go.mod") || eq_ci(base, "go.sum") || eq_ci(base, "go.work") {
        return FileIconId::GoMod;
    }
    if eq_ci(base, "dockerfile") || starts_ci(base, "dockerfile.") || ends_ci(base, ".dockerfile") {
        return FileIconId::Docker;
    }
    if eq_ci(base, ".dockerignore") {
        return FileIconId::DockerIgnore;
    }
    if starts_ci(base, "docker-compose.") || starts_ci(base, "compose.") && (ends_ci(base, ".yml") || ends_ci(base, ".yaml")) {
        return FileIconId::DockerCompose;
    }
    if eq_ci(base, "makefile") || eq_ci(base, "gnumakefile") {
        return FileIconId::Makefile;
    }
    if eq_ci(base, "cmakelists.txt") || ends_ci(base, ".cmake") {
        return FileIconId::CMake;
    }
    if eq_ci(base, "justfile") || eq_ci(base, ".justfile") {
        return FileIconId::Just;
    }
    if eq_ci(base, ".gitignore") || eq_ci(base, ".gitattributes") || eq_ci(base, ".gitmodules") || eq_ci(base, ".gitkeep") {
        return FileIconId::Git;
    }
    if eq_ci(base, ".editorconfig") {
        return FileIconId::EditorConfig;
    }
    if starts_ci(base, ".env") || ends_ci(base, ".env") {
        return FileIconId::Env;
    }
    if starts_ci(base, "readme") {
        return FileIconId::Readme;
    }
    if starts_ci(base, "license") || starts_ci(base, "licence") || eq_ci(base, "copying") {
        return FileIconId::License;
    }
    if starts_ci(base, "changelog") || starts_ci(base, "changes.md") {
        return FileIconId::Changelog;
    }
    if starts_ci(base, "tsconfig") && ends_ci(base, ".json") {
        return FileIconId::TypeScriptConfig;
    }
    if starts_ci(base, "jsconfig") && ends_ci(base, ".json") {
        return FileIconId::JavaScriptConfig;
    }
    if starts_ci(base, "biome.json") {
        return FileIconId::Biome;
    }
    if starts_ci(base, "eslint") || starts_ci(base, ".eslint") {
        return FileIconId::Eslint;
    }
    if starts_ci(base, "prettier") || starts_ci(base, ".prettier") {
        return FileIconId::Prettier;
    }
    if starts_ci(base, "tailwind.config.") {
        return FileIconId::Tailwind;
    }
    if starts_ci(base, "vitest.config.") {
        return FileIconId::Vitest;
    }
    if starts_ci(base, "vite.config.") {
        return FileIconId::Vite;
    }
    if starts_ci(base, "next.config.") {
        return FileIconId::Next;
    }
    if starts_ci(base, "nuxt.config.") {
        return FileIconId::Nuxt;
    }
    if eq_ci(base, "tauri.conf.json") {
        return FileIconId::Tauri;
    }
    if (path_or_name.contains(".github/workflows/") || path_or_name.contains(".github\\workflows\\"))
        && (ends_ci(base, ".yml") || ends_ci(base, ".yaml"))
    {
        return FileIconId::Workflow;
    }

    // 2. Compound suffixes
    if ends_ci(base, ".d.ts") || ends_ci(base, ".d.mts") || ends_ci(base, ".d.cts") {
        return FileIconId::TypeScriptDef;
    }
    if ends_ci(base, ".test.ts") || ends_ci(base, ".spec.ts") || ends_ci(base, ".test.tsx") || ends_ci(base, ".spec.tsx") {
        return FileIconId::TypeScriptTest;
    }
    if ends_ci(base, ".test.js") || ends_ci(base, ".spec.js") || ends_ci(base, ".test.jsx") || ends_ci(base, ".spec.jsx") {
        return FileIconId::JavaScriptTest;
    }
    if ends_ci(base, ".tar.gz") || ends_ci(base, ".tar.xz") || ends_ci(base, ".tar.bz2") || ends_ci(base, ".tar.zst") {
        return FileIconId::Zip;
    }

    // 3. Extension matching (stack-lowercased, zero heap allocation)
    let Some((_, ext)) = base.rsplit_once('.') else {
        return FileIconId::DefaultFile;
    };
    if ext.is_empty() || ext.len() > 16 {
        return FileIconId::DefaultFile;
    }
    let mut buf = [0u8; 16];
    for (i, b) in ext.bytes().enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    let ext_low = std::str::from_utf8(&buf[..ext.len()]).unwrap_or("");
    match ext_low {
        // Languages
        "rs" => FileIconId::Rust,
        "ts" | "mts" | "cts" => FileIconId::TypeScript,
        "tsx" => FileIconId::TypeScriptReact,
        "js" | "mjs" | "cjs" => FileIconId::JavaScript,
        "jsx" => FileIconId::JavaScriptReact,
        "py" | "pyi" | "pyw" => FileIconId::Python,
        "pyc" | "pyo" | "pyd" => FileIconId::PythonCompiled,
        "go" => FileIconId::Go,
        "c" => FileIconId::C,
        "h" => FileIconId::CHeader,
        "cpp" | "cc" | "cxx" => FileIconId::Cpp,
        "hpp" | "hh" | "hxx" => FileIconId::CppHeader,
        "cs" | "csx" => FileIconId::CSharp,
        "java" | "jar" => FileIconId::Java,
        "kt" | "kts" => FileIconId::Kotlin,
        "swift" => FileIconId::Swift,
        "zig" => FileIconId::Zig,
        "rb" | "erb" => FileIconId::Ruby,
        "php" => FileIconId::Php,
        "lua" => FileIconId::Lua,
        "pl" | "pm" => FileIconId::Perl,
        "r" => FileIconId::R,
        "jl" => FileIconId::Julia,
        "dart" => FileIconId::Dart,
        "scala" | "sc" => FileIconId::Scala,
        "ex" | "exs" => FileIconId::Elixir,
        "erl" | "hrl" => FileIconId::Erlang,
        "hs" | "lhs" => FileIconId::Haskell,
        "clj" | "cljs" | "edn" => FileIconId::Clojure,
        "ml" | "mli" => FileIconId::OCaml,
        "fs" | "fsi" | "fsx" => FileIconId::FSharp,
        "nix" => FileIconId::Nix,
        "sh" | "bash" | "zsh" | "fish" | "ksh" => FileIconId::Bash,
        "ps1" | "psm1" | "psd1" => FileIconId::PowerShell,
        "bat" | "cmd" => FileIconId::Batch,
        "tex" | "sty" | "bib" => FileIconId::Latex,
        "typ" => FileIconId::Typst,
        "graphql" | "gql" => FileIconId::GraphQl,
        "proto" => FileIconId::Proto,
        "tf" | "tfvars" | "hcl" => FileIconId::Terraform,
        "prisma" => FileIconId::Prisma,
        "sol" => FileIconId::Solidity,
        "wgsl" | "glsl" | "hlsl" | "vert" | "frag" => FileIconId::Shader,
        "wasm" | "wat" => FileIconId::WebAssembly,
        "asm" | "s" => FileIconId::Assembly,

        // Web / Styling
        "html" | "htm" => FileIconId::Html,
        "css" => FileIconId::Css,
        "scss" | "sass" => FileIconId::Sass,
        "less" => FileIconId::Less,
        "vue" => FileIconId::Vue,
        "svelte" => FileIconId::Svelte,
        "astro" => FileIconId::Astro,
        "xml" | "plist" | "xaml" => FileIconId::Xml,
        "svg" => FileIconId::Svg,

        // Data / Config / Docs
        "json" | "jsonc" | "json5" => FileIconId::Json,
        "yaml" | "yml" => FileIconId::Yaml,
        "toml" => FileIconId::Toml,
        "ini" | "cfg" | "conf" | "properties" => FileIconId::Properties,
        "config" => FileIconId::Config,
        "lock" => FileIconId::Lock,
        "diff" | "patch" => FileIconId::Diff,
        "log" => FileIconId::Log,
        "md" | "markdown" => FileIconId::Markdown,
        "mdx" => FileIconId::MarkdownMdx,
        "txt" => FileIconId::Text,
        "pdf" => FileIconId::Pdf,
        "csv" | "tsv" => FileIconId::Csv,
        "xls" | "xlsx" => FileIconId::MsExcel,
        "doc" | "docx" => FileIconId::MsWord,
        "ppt" | "pptx" => FileIconId::MsPowerPoint,
        "ipynb" => FileIconId::Jupyter,
        "mmd" | "mermaid" => FileIconId::Mermaid,

        // Media / Archives / Binary
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif" | "tif" | "tiff" => {
            FileIconId::Image
        }
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" => FileIconId::Audio,
        "mp4" | "webm" | "mov" | "mkv" | "avi" => FileIconId::Video,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" => FileIconId::Zip,
        "exe" | "msi" | "app" => FileIconId::Exe,
        "dll" | "so" | "dylib" | "a" | "lib" => FileIconId::Lib,
        "bin" | "dat" | "o" | "obj" | "pdb" | "class" => FileIconId::Binary,
        "sql" | "db" | "sqlite" | "sqlite3" | "parquet" | "arrow" => FileIconId::Database,
        "ttf" | "otf" | "woff" | "woff2" | "eot" => FileIconId::Font,
        "pem" | "key" | "crt" | "cer" | "pub" => FileIconId::Key,
        "glb" | "gltf" | "stl" | "obj3d" | "fbx" => FileIconId::Model3d,
        _ => FileIconId::DefaultFile,
    }
}

/// Zero-allocation folder icon resolver with open/closed variants.
pub fn resolve_folder_icon(name_or_path: &str, expanded: bool) -> FileIconId {
    let base = file_base(name_or_path);
    let mut buf = [0u8; 32];
    let n = base.len().min(buf.len());
    for (i, b) in base.bytes().take(n).enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    let key = if base.len() <= buf.len() {
        std::str::from_utf8(&buf[..n]).unwrap_or("")
    } else {
        ""
    };
    let pair = |closed, open| if expanded { open } else { closed };
    match key {
        "src" | "source" => pair(FileIconId::FolderSrc, FileIconId::FolderSrcOpen),
        "doc" | "docs" => pair(FileIconId::FolderDocs, FileIconId::FolderDocsOpen),
        "test" | "tests" | "__tests__" | "spec" | "specs" => {
            pair(FileIconId::FolderTests, FileIconId::FolderTestsOpen)
        }
        "asset" | "assets" | "static" => pair(FileIconId::FolderAssets, FileIconId::FolderAssetsOpen),
        "public" | "www" => pair(FileIconId::FolderPublic, FileIconId::FolderPublicOpen),
        "component" | "components" | "ui" => {
            pair(FileIconId::FolderComponents, FileIconId::FolderComponentsOpen)
        }
        "view" | "views" | "pages" | "screens" => {
            pair(FileIconId::FolderViews, FileIconId::FolderViewsOpen)
        }
        "script" | "scripts" | "bin" | "tools" => {
            pair(FileIconId::FolderScripts, FileIconId::FolderScriptsOpen)
        }
        "node_modules" => pair(FileIconId::FolderNode, FileIconId::FolderNodeOpen),
        "dist" | "build" | "out" | "target" | "release" => {
            pair(FileIconId::FolderDist, FileIconId::FolderDistOpen)
        }
        ".git" => pair(FileIconId::FolderGit, FileIconId::FolderGitOpen),
        ".github" => pair(FileIconId::FolderGithub, FileIconId::FolderGithubOpen),
        "workflows" => pair(FileIconId::FolderWorkflows, FileIconId::FolderWorkflowsOpen),
        ".vscode" => pair(FileIconId::FolderVscode, FileIconId::FolderVscodeOpen),
        "config" | "configs" | ".config" | "settings" => {
            pair(FileIconId::FolderConfig, FileIconId::FolderConfigOpen)
        }
        "img" | "imgs" | "image" | "images" | "icons" | "icon" => {
            pair(FileIconId::FolderImages, FileIconId::FolderImagesOpen)
        }
        "pkg" | "pkgs" | "package" | "packages" | "crates" => {
            pair(FileIconId::FolderPackages, FileIconId::FolderPackagesOpen)
        }
        "util" | "utils" | "helper" | "helpers" | "common" | "shared" => {
            pair(FileIconId::FolderUtils, FileIconId::FolderUtilsOpen)
        }
        "lib" | "libs" | "vendor" => pair(FileIconId::FolderLib, FileIconId::FolderLibOpen),
        "app" | "apps" => pair(FileIconId::FolderApp, FileIconId::FolderAppOpen),
        "style" | "styles" | "css" => pair(FileIconId::FolderStyles, FileIconId::FolderStylesOpen),
        "api" | "apis" | "routes" => pair(FileIconId::FolderApi, FileIconId::FolderApiOpen),
        "db" | "database" | "migrations" => {
            pair(FileIconId::FolderDatabase, FileIconId::FolderDatabaseOpen)
        }
        "type" | "types" | "models" => pair(FileIconId::FolderTypes, FileIconId::FolderTypesOpen),
        "hook" | "hooks" | "state" | "store" => {
            pair(FileIconId::FolderHooks, FileIconId::FolderHooksOpen)
        }
        "locale" | "locales" | "i18n" | "lang" => {
            pair(FileIconId::FolderLocales, FileIconId::FolderLocalesOpen)
        }
        "theme" | "themes" => pair(FileIconId::FolderThemes, FileIconId::FolderThemesOpen),
        "example" | "examples" | "demo" | "demos" => {
            pair(FileIconId::FolderExamples, FileIconId::FolderExamplesOpen)
        }
        ".cargo" => pair(FileIconId::FolderCargo, FileIconId::FolderCargoOpen),
        "docker" | ".docker" => pair(FileIconId::FolderDocker, FileIconId::FolderDockerOpen),
        _ => pair(FileIconId::DefaultFolder, FileIconId::DefaultFolderOpen),
    }
}

/// Reactive file icon: Catppuccin Mocha/Latte in `Color` mode, Lucide monochrome in `Mono` mode.
/// Keeps `PointerEvents::None` so parent hover pills and tab drags are unaffected.
pub fn file_type_icon(
    path_or_name: String,
    size: f32,
    appearance: Memo<AppearanceMode>,
    icon_style: Signal<FileIconStyle>,
    mono_tone: &'static str,
    dim_opacity: f32,
) -> impl IntoElement {
    let id = resolve_file_icon(&path_or_name);
    let (mono_icon, _) = crate::ui::icons::file_icon_for_path(&path_or_name);
    view()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(dynamic(move || {
            if icon_style.get() == FileIconStyle::Color {
                let dark = appearance.get() == AppearanceMode::Dark;
                image(file_icon_uri(id, dark))
                    .w(px(size))
                    .h(px(size))
                    .opacity(dim_opacity)
                    .into_element()
            } else {
                icon(mono_icon, size, appearance, mono_tone).into_element()
            }
        }))
}

/// Reactive folder icon: Catppuccin Mocha/Latte in `Color` mode, Lucide monochrome in `Mono` mode.
pub fn folder_type_icon(
    name_or_path: String,
    expanded: bool,
    size: f32,
    appearance: Memo<AppearanceMode>,
    icon_style: Signal<FileIconStyle>,
) -> impl IntoElement {
    let id = resolve_folder_icon(&name_or_path, expanded);
    let mono_icon = if expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    };
    view()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(dynamic(move || {
            if icon_style.get() == FileIconStyle::Color {
                let dark = appearance.get() == AppearanceMode::Dark;
                image(file_icon_uri(id, dark))
                    .w(px(size))
                    .h(px(size))
                    .into_element()
            } else {
                icon(mono_icon, size, appearance, "fg-secondary").into_element()
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_exact_compound_extension_and_folder_icons() {
        assert_eq!(resolve_file_icon("Cargo.toml"), FileIconId::Cargo);
        assert_eq!(resolve_file_icon("/repo/Cargo.lock"), FileIconId::CargoLock);
        assert_eq!(resolve_file_icon("src/main.RS"), FileIconId::Rust);
        assert_eq!(resolve_file_icon("types/env.d.ts"), FileIconId::TypeScriptDef);
        assert_eq!(resolve_file_icon("app.test.tsx"), FileIconId::TypeScriptTest);
        assert_eq!(resolve_file_icon("archive.tar.gz"), FileIconId::Zip);
        assert_eq!(resolve_file_icon(".github/workflows/ci.yml"), FileIconId::Workflow);
        assert_eq!(resolve_file_icon("README.md"), FileIconId::Readme);
        assert_eq!(resolve_file_icon("Dockerfile"), FileIconId::Docker);
        assert_eq!(resolve_file_icon("mystery.qqq"), FileIconId::DefaultFile);

        assert_eq!(resolve_folder_icon("src", false), FileIconId::FolderSrc);
        assert_eq!(resolve_folder_icon("src", true), FileIconId::FolderSrcOpen);
        assert_eq!(resolve_folder_icon("crates", false), FileIconId::FolderPackages);
        assert_eq!(resolve_folder_icon("random_dir", false), FileIconId::DefaultFolder);
        assert_eq!(resolve_folder_icon("random_dir", true), FileIconId::DefaultFolderOpen);
    }

    #[test]
    fn all_embedded_svgs_are_non_empty_and_encode_cleanly() {
        for &id in FileIconId::ALL {
            assert!(id.svg(true).contains("<svg"));
            assert!(id.svg(false).contains("<svg"));
        }
        let uri = file_icon_uri(FileIconId::Rust, true);
        assert!(uri.starts_with("data:image/svg+xml,"));
        assert!(uri.contains("%23fab387") || uri.contains("fab387"));
    }
}
