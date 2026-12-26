//! Files elsewhere (in containers, volumes and virtual machines), and safe
//! changes to local ones.

mod host;
mod listing;

use std::path::Path;

use anyhow::{Context as _, Result};

pub use host::{FileContents, FileHost, join, parent};
pub use listing::FileEntry;

/// Quote text so that `sh` takes it as one word.
pub fn shell_quote(text: &str) -> String {
  format!("'{}'", text.replace('\'', r"'\''"))
}

/// Replace a file's contents in one step, so that a failure cannot leave half
/// of them. A link stays a link, and permissions stay as they are; a new file
/// is readable by its owner only.
pub fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
  let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
  let name = resolved.file_name().unwrap_or_default().to_string_lossy();
  let partial = resolved.with_file_name(format!(".{name}.dockside.tmp"));
  write_private(&partial, bytes).with_context(|| format!("writing {}", partial.display()))?;
  if let Ok(existing) = std::fs::metadata(&resolved) {
    std::fs::set_permissions(&partial, existing.permissions())
      .with_context(|| format!("setting permissions on {}", partial.display()))?;
  }
  std::fs::rename(&partial, &resolved).with_context(|| format!("replacing {}", resolved.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  use std::io::Write;
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create(true).truncate(true);
  #[cfg(unix)]
  std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
  options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn quoted_text_is_one_word() {
    assert_eq!(shell_quote("it's; rm -rf $HOME"), r"'it'\''s; rm -rf $HOME'");
  }
}
