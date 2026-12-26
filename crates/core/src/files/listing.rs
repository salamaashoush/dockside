//! What the shells of other systems say is in a folder.

use std::cmp::Ordering;
use std::collections::HashMap;

use jiff::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
  pub name: String,
  pub path: String,
  /// Also of a link that leads to a folder.
  pub is_dir: bool,
  pub is_symlink: bool,
  /// A link that leads nowhere, or outside of what is shown.
  pub is_broken: bool,
  pub size: u64,
  pub permissions: String,
  pub owner: String,
  pub modified: Option<Timestamp>,
  /// How the listing words the time, when it is not exact.
  pub modified_text: String,
}

impl FileEntry {
  pub fn display_size(&self) -> String {
    if self.is_dir {
      "-".to_string()
    } else {
      bytesize::ByteSize(self.size).to_string()
    }
  }
}

/// What the script of [`FileHost::list`](super::FileHost::list) printed for
/// the folder `parent`.
pub fn parse(output: &str, parent: &str) -> Vec<FileEntry> {
  let (listing, links) = output.split_once("//links\n").unwrap_or((output, ""));
  let mut entries = match listing.split_once('\n') {
    Some(("stat", lines)) => lines.lines().filter_map(|line| parse_stat(line, parent)).collect(),
    Some((_, lines)) => parse_listing(lines, parent),
    None => Vec::new(),
  };
  let links: HashMap<&str, &str> = links
    .lines()
    .filter_map(|line| line.split_once(' ').map(|(kind, name)| (name, kind)))
    .collect();
  for entry in entries.iter_mut().filter(|entry| entry.is_symlink) {
    let kind = links.get(entry.name.as_str()).copied();
    entry.is_dir = kind == Some("folder");
    entry.is_broken = kind == Some("broken");
  }
  entries
}

/// `-rw-r--r-- 12 1767225600 root ./name`
fn parse_stat(line: &str, parent: &str) -> Option<FileEntry> {
  let mut fields = line.splitn(5, ' ');
  let permissions = fields.next()?;
  let size = fields.next()?.parse().ok()?;
  let modified = fields.next()?.parse().ok().and_then(crate::time::from_unix);
  let owner = fields.next()?;
  let name = fields.next()?.strip_prefix("./")?;
  Some(FileEntry {
    name: name.to_string(),
    path: super::join(parent, name),
    is_dir: permissions.starts_with('d'),
    is_symlink: permissions.starts_with('l'),
    is_broken: false,
    size,
    permissions: permissions.to_string(),
    owner: owner.to_string(),
    modified,
    modified_text: String::new(),
  })
}

/// The entries `ls -la` printed for the directory `parent`, directories first.
fn parse_listing(output: &str, parent: &str) -> Vec<FileEntry> {
  let mut entries: Vec<FileEntry> = output.lines().filter_map(|line| parse_line(line, parent)).collect();
  entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
    (true, false) => Ordering::Less,
    (false, true) => Ordering::Greater,
    _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
  });
  entries
}

fn parse_line(line: &str, parent: &str) -> Option<FileEntry> {
  let mut rest = line;
  let mut field = || {
    let start = rest.trim_start();
    let end = start.find(char::is_whitespace)?;
    let (word, tail) = start.split_at(end);
    rest = tail;
    Some(word)
  };

  let permissions = field()?;
  if !permissions.starts_with(['-', 'd', 'l', 'b', 'c', 'p', 's']) || permissions.len() < 10 {
    return None;
  }
  let _links = field()?;
  let owner = field()?;
  let _group = field()?;
  let size = if permissions.starts_with(['b', 'c']) {
    // Devices have a major and minor number in place of a size.
    let _major = field()?;
    let _minor = field()?;
    0
  } else {
    field()?.parse().ok()?
  };
  // `2026-01-31 10:00`, or `Jan 31 10:00`.
  let date = field()?;
  let modified_text = if date.contains('-') {
    format!("{date} {}", field()?)
  } else {
    format!("{date} {} {}", field()?, field()?)
  };

  // Exactly one space separates the date from the name, which may itself
  // start with, end with, or contain runs of spaces.
  let shown = rest.strip_prefix(' ')?;
  let is_symlink = permissions.starts_with('l');
  let name = match shown.split_once(" -> ") {
    Some((name, _)) if is_symlink => name,
    _ => shown,
  };
  if matches!(name, "" | "." | "..") {
    return None;
  }
  Some(FileEntry {
    name: name.to_string(),
    path: format!("{}/{name}", parent.trim_end_matches('/')),
    is_dir: permissions.starts_with('d'),
    is_symlink,
    size,
    permissions: permissions.to_string(),
    owner: owner.to_string(),
    is_broken: false,
    modified: None,
    modified_text,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  const BUSYBOX: &str = "\
total 316
drwxr-xr-x    3 root     root          4096 Dec 25 22:32 .
drwxr-xr-x    1 root     root          4096 Dec 25 22:32 ..
-rw-r--r--    1 root     root        307200 Dec 25 22:32 blob.bin
drwxr-xr-x    3 root     root          4096 Dec 25 22:32 conf dir
lrwxrwxrwx    1 root     root             8 Dec 25 22:32 dlink -> conf dir
-rw-r--r--    1 app      app             10 Dec 25  2024 app  two.toml
crw-rw-rw-    1 root     root        1,   3 Dec 25 22:32 null";

  #[test]
  fn reads_the_listing_of_a_small_image() {
    let entries = parse_listing(BUSYBOX, "/etc/");
    let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["conf dir", "app  two.toml", "blob.bin", "dlink", "null"]);
    assert_eq!(entries[0].path, "/etc/conf dir");
    assert_eq!(entries[1].owner, "app");
    assert_eq!(entries[1].modified_text, "Dec 25 2024");
    assert_eq!(entries[2].size, 307_200);
    assert!(entries[3].is_symlink);
  }

  #[test]
  fn reads_iso_dates() {
    let line = "-rw-r--r-- 1 root root 12 2026-01-31 10:00 a -> b";
    let entries = parse_listing(line, "/");
    assert_eq!(entries[0].name, "a -> b", "only links have a target");
    assert_eq!(entries[0].path, "/a -> b");
    assert_eq!(entries[0].modified_text, "2026-01-31 10:00");
  }

  #[test]
  fn error_text_is_not_an_entry() {
    assert_eq!(parse_listing("ls: /x: No such file or directory", "/"), []);
  }

  #[test]
  fn sizes_are_only_shown_for_files() {
    let mut entry = parse_listing(BUSYBOX, "/").remove(0);
    assert_eq!(entry.display_size(), "-");
    entry.is_dir = false;
    entry.size = 0;
    assert_eq!(entry.display_size(), "0 B");
    entry.size = 500;
    assert_eq!(entry.display_size(), "500 B");
    entry.size = 1536;
    assert_eq!(entry.display_size(), "1.5 KiB");
    entry.size = 5 * 1024 * 1024;
    assert_eq!(entry.display_size(), "5.0 MiB");
    entry.size = 2 * 1024 * 1024 * 1024;
    assert_eq!(entry.display_size(), "2.0 GiB");
    entry.is_symlink = true;
    entry.size = 42;
    assert_eq!(entry.display_size(), "42 B");
  }

  #[test]
  fn reads_exact_listings_and_where_links_lead() {
    let output = "stat
drwxr-xr-x 4096 1767225600 root ./conf dir
lrwxrwxrwx 8 1767225600 root ./dlink
lrwxrwxrwx 8 1767225600 root ./gone
lrwxrwxrwx 8 1767225600 root ./flink
-rw-r--r-- 10 1767225600 app ./app  two.toml
//links
folder dlink
broken gone
";
    let entries = parse(output, "/etc");
    let of = |name: &str| entries.iter().find(|entry| entry.name == name).unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(of("app  two.toml").path, "/etc/app  two.toml");
    assert_eq!(of("app  two.toml").modified.unwrap().as_second(), 1_767_225_600);
    assert!(of("conf dir").is_dir && !of("conf dir").is_symlink);
    assert!(of("dlink").is_dir && of("dlink").is_symlink);
    assert!(of("gone").is_broken && !of("flink").is_broken && !of("flink").is_dir);
    assert_eq!(parse(&format!("ls\n{BUSYBOX}\n//links\nfolder dlink\n"), "/").len(), 5);
    assert_eq!(parse("ls\ntotal 0\n//links\n", "/"), []);
  }
}
