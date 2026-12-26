/// The language of a file, by its name or by what its first line says runs it.
pub fn detect_language_from_path(path: &str, first_line: &str) -> &'static str {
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
    "conf" if path.contains("nginx") => "nginx",
    "ini" | "cfg" | "conf" | "service" | "timer" => "ini",
    "env" => "dotenv",
    // Shell
    "sh" | "bash" | "zsh" | "ash" => "bash",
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
        "makefile" | "gnumakefile" => "make",
        "cmakelists.txt" => "cmake",
        ".gitignore" | ".dockerignore" => "gitignore",
        ".bashrc" | ".zshrc" | ".profile" | "profile" => "bash",
        "cargo.toml" | "cargo.lock" => "toml",
        "package.json" | "tsconfig.json" => "json",
        _ => interpreter(first_line),
      }
    }
  }
}

/// What `#!/usr/bin/env python3` runs.
fn interpreter(first_line: &str) -> &'static str {
  let Some(command) = first_line.strip_prefix("#!") else {
    return "text";
  };
  let mut words = command
    .split_whitespace()
    .map(|word| word.rsplit('/').next().unwrap_or(word));
  let program = words
    .find(|word| *word != "env" && !word.starts_with('-'))
    .unwrap_or_default();
  match program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
    "sh" | "bash" | "ash" | "dash" | "zsh" => "bash",
    "python" => "python",
    "node" => "javascript",
    "perl" => "perl",
    "ruby" => "ruby",
    "php" => "php",
    "lua" => "lua",
    _ => "text",
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn names_come_before_first_lines() {
    let language = detect_language_from_path;
    assert_eq!(language("/etc/nginx/conf.d/default.conf", ""), "nginx");
    assert_eq!(language("/etc/my.conf", ""), "ini");
    assert_eq!(language("/app/Dockerfile", ""), "dockerfile");
    assert_eq!(language("/docker-entrypoint.sh", "#!/bin/sh"), "bash");
    assert_eq!(language("/usr/bin/tool", "#!/usr/bin/env -S python3.12 -u"), "python");
    assert_eq!(language("/etc/passwd", "root:x:0:0"), "text");
  }
}
