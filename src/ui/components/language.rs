/// Detect programming language from file path for syntax highlighting
pub fn detect_language_from_path(path: &str) -> &'static str {
  let extension = path.rsplit('.').next().unwrap_or("").to_lowercase();
  match extension.as_str() {
    // Rust
    "rs" => "rust",
    // JavaScript/TypeScript
    "js" | "mjs" | "cjs" => "javascript",
    "ts" | "mts" | "cts" => "typescript",
    "jsx" => "jsx",
    "tsx" => "tsx",
    // Web
    "html" | "htm" => "html",
    "css" => "css",
    "scss" | "sass" => "scss",
    "less" => "less",
    // Data formats
    "json" => "json",
    "yaml" | "yml" => "yaml",
    "toml" => "toml",
    "xml" => "xml",
    "csv" => "csv",
    // Config files
    "ini" | "cfg" | "conf" => "ini",
    "env" => "dotenv",
    // Shell
    "sh" | "bash" | "zsh" => "shell",
    "fish" => "fish",
    "ps1" | "psm1" => "powershell",
    // Systems
    "c" | "h" => "c",
    "cpp" | "cc" | "cxx" | "hpp" | "hxx" => "cpp",
    "go" => "go",
    "py" | "pyw" => "python",
    "rb" => "ruby",
    "php" => "php",
    "java" => "java",
    "kt" | "kts" => "kotlin",
    "swift" => "swift",
    "m" | "mm" => "objective-c",
    "cs" => "csharp",
    "fs" | "fsi" | "fsx" => "fsharp",
    "scala" => "scala",
    "lua" => "lua",
    "pl" | "pm" => "perl",
    "r" => "r",
    "jl" => "julia",
    "ex" | "exs" => "elixir",
    "erl" | "hrl" => "erlang",
    "hs" | "lhs" => "haskell",
    "clj" | "cljs" | "cljc" => "clojure",
    "lisp" | "lsp" | "cl" => "lisp",
    "scm" | "ss" => "scheme",
    // Documentation
    "md" | "markdown" => "markdown",
    "rst" => "restructuredtext",
    "tex" | "latex" => "latex",
    // Database
    "sql" => "sql",
    // Docker/DevOps
    "dockerfile" => "dockerfile",
    "tf" | "tfvars" => "terraform",
    "nix" => "nix",
    // Logs
    "log" => "log",
    // Default
    _ => {
      // Check for common config files by name
      let filename = path.rsplit('/').next().unwrap_or(path).to_lowercase();
      match filename.as_str() {
        "dockerfile" => "dockerfile",
        "makefile" | "gnumakefile" => "makefile",
        "cmakelists.txt" => "cmake",
        ".gitignore" | ".dockerignore" => "gitignore",
        ".bashrc" | ".zshrc" | ".profile" => "shell",
        "cargo.toml" | "cargo.lock" => "toml",
        "package.json" | "tsconfig.json" => "json",
        _ => "plaintext",
      }
    }
  }
}
