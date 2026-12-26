//! Files of containers, volumes and virtual machines, all of which are
//! reached by running scripts and by moving archives.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::listing::parse;
use super::{FileEntry, shell_quote};
use crate::colima::ColimaClient;
use crate::docker::DockerClient;

/// Something with a file system. Paths are absolute, and those of a volume
/// begin at the volume.
#[derive(Clone)]
pub enum FileHost {
  Container { docker: DockerClient, id: String },
  Volume { docker: DockerClient, name: String },
  Machine { name: String },
}

/// The beginning of a file, which may be all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContents {
  pub bytes: Vec<u8>,
  /// Of the whole file.
  pub size: u64,
  /// Whether there is more than `bytes`.
  pub is_cut: bool,
}

impl FileContents {
  /// The contents as text, unless they are something else.
  pub fn text(&self) -> Option<String> {
    let start = &self.bytes[..self.bytes.len().min(8 * 1024)];
    if start.contains(&0) {
      return None;
    }
    match String::from_utf8(self.bytes.clone()) {
      Ok(text) => Some(text),
      // The cut may have gone through a character.
      Err(err) if self.is_cut && err.utf8_error().error_len().is_none() => {
        let end = err.utf8_error().valid_up_to();
        Some(String::from_utf8_lossy(&self.bytes[..end]).into_owned())
      }
      Err(_) => None,
    }
  }
}

pub fn parent(path: &str) -> String {
  match path.trim_end_matches('/').rsplit_once('/') {
    None | Some(("", _)) => "/".to_string(),
    Some((parent, _)) => parent.to_string(),
  }
}

pub fn join(folder: &str, name: &str) -> String {
  format!("{}/{name}", folder.trim_end_matches('/'))
}

fn name_of(path: &str) -> &str {
  path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

/// A name that no file in `folder` has, as close to `name` as possible.
fn free_name(folder: &Path, name: &str) -> PathBuf {
  let wanted = Path::new(name);
  let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
  let extension = wanted
    .extension()
    .map(|extension| format!(".{}", extension.to_string_lossy()));
  let extension = extension.unwrap_or_default();
  let others = (2..).map(|n| format!("{stem} {n}{extension}"));
  let mut names = std::iter::once(name.to_string())
    .chain(others)
    .map(|name| folder.join(name));
  names
    .find(|path| path.symlink_metadata().is_err())
    .unwrap_or_else(|| folder.join(name))
}

/// Refuse what can't be meant, whatever asked for it.
fn check_name(name: &str) -> Result<()> {
  if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
    bail!("“{name}” can't be the name of a file");
  }
  Ok(())
}

impl FileHost {
  /// Where scripts find the root of this.
  fn root(&self) -> &'static str {
    match self {
      Self::Volume { .. } => crate::docker::VOLUME_MOUNT,
      _ => "",
    }
  }

  fn inside(&self, path: &str) -> String {
    join(self.root(), path.trim_start_matches('/'))
  }

  /// The path here of something that scripts see at `target`.
  fn outside(&self, target: &str) -> Option<String> {
    match target.strip_prefix(self.root())? {
      "" => Some("/".to_string()),
      inner if inner.starts_with('/') => Some(inner.to_string()),
      _ => None,
    }
  }

  /// [`inside`](Self::inside), as one word of a script.
  fn word(&self, path: &str) -> String {
    shell_quote(&self.inside(path))
  }

  /// Run `script` as root and return what it prints.
  async fn run(&self, script: &str) -> Result<Vec<u8>> {
    match self {
      Self::Container { docker, id } => docker.run_as_root(id, script).await,
      Self::Volume { docker, name } => {
        let helper = docker.volume_helper(name).await?;
        docker.run_as_root(&helper, script).await
      }
      Self::Machine { name } => {
        let (name, script) = (name.clone(), script.to_string());
        tokio::task::spawn_blocking(move || ColimaClient::run_as_root(&name, &script)).await?
      }
    }
  }

  pub async fn list(&self, folder: &str) -> Result<Vec<FileEntry>> {
    let script = format!(
      "root={root}
cd {folder} || exit 1
found=$(find . ! -name . -prune -exec stat -c '%A %s %Y %U %n' {{}} + 2>/dev/null)
if [ -n \"$found\" ]; then
  printf 'stat\\n%s\\n' \"$found\"
else
  echo ls
  ls -la
fi
echo //links
for link in .* *; do
  [ -L \"$link\" ] || continue
  if [ -n \"$root\" ]; then
    # Here a link may lead to the same path outside of what is shown.
    case \"$(readlink -f \"$link\" 2>/dev/null)\" in
      \"$root\"/*) ;;
      *) printf 'broken %s\\n' \"$link\"; continue ;;
    esac
  fi
  if [ -d \"$link\" ]; then printf 'folder %s\\n' \"$link\"
  elif [ ! -e \"$link\" ]; then printf 'broken %s\\n' \"$link\"
  fi
done",
      folder = self.word(folder),
      root = self.root(),
    );
    let output = self.run(&script).await?;
    Ok(parse(&String::from_utf8_lossy(&output), folder))
  }

  /// Read up to `limit` bytes.
  pub async fn read(&self, path: &str, limit: usize) -> Result<FileContents> {
    let script = format!(
      "[ -e {path} ] || {{ echo \"There is no such file\" >&2; exit 1; }}
[ -d {path} ] && {{ echo \"This is a folder\" >&2; exit 1; }}
[ -f {path} ] || {{ echo \"This isn't a file with contents\" >&2; exit 1; }}
stat -L -c %s {path} 2>/dev/null || wc -c < {path}
head -c {more} {path}",
      path = self.word(path),
      more = limit + 1,
    );
    let output = self.run(&script).await?;
    let line = output
      .iter()
      .position(|byte| *byte == b'\n')
      .context("The file has no size")?;
    let size = std::str::from_utf8(&output[..line])?.trim().parse::<u64>()?;
    let mut bytes = output[line + 1..].to_vec();
    let is_cut = bytes.len() > limit;
    bytes.truncate(limit);
    Ok(FileContents {
      size: size.max(bytes.len() as u64),
      bytes,
      is_cut,
    })
  }

  /// Where a link leads.
  pub async fn resolve(&self, path: &str) -> Result<String> {
    let output = self.run(&format!("readlink -f {}", self.word(path))).await?;
    let target = String::from_utf8_lossy(&output).trim().to_string();
    if target.is_empty() {
      bail!("The link leads nowhere");
    }
    self
      .outside(&target)
      .with_context(|| format!("The link leads outside the volume, to {target}"))
  }

  /// Replace what is in a file, or make it. Its owner and permissions stay.
  pub async fn write(&self, path: &str, contents: Vec<u8>) -> Result<()> {
    let folder = parent(path);
    check_name(name_of(path))?;
    let partial = format!(".dockside-{}-{}", std::process::id(), rand_suffix());
    let archive = tokio::task::spawn_blocking({
      let partial = partial.clone();
      move || -> Result<File> {
        let mut archive = tar::Builder::new(tempfile::tempfile()?);
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o600);
        archive.append_data(&mut header, &partial, contents.as_slice())?;
        rewound(archive.into_inner()?)
      }
    });
    self.unpack(archive.await??, &folder).await?;
    let script = format!(
      "is_new=; [ -e {path} ] || is_new=1
cat {partial} > {path}
result=$?
rm -f {partial}
[ -z \"$is_new\" ] || {own}
exit $result",
      path = self.word(path),
      partial = self.word(&join(&folder, &partial)),
      own = self.give_to_folder(path, &folder),
    );
    self.run(&script).await.map(drop)
  }

  /// A command that gives `path` the owner of `folder`, since root makes it.
  fn give_to_folder(&self, path: &str, folder: &str) -> String {
    format!(
      "chown -R \"$(stat -c %u:%g {})\" {} 2>/dev/null",
      self.word(folder),
      self.word(path)
    )
  }

  pub async fn make_folder(&self, path: &str) -> Result<()> {
    check_name(name_of(path))?;
    let own = self.give_to_folder(path, &parent(path));
    let script = format!("mkdir {} || exit 1\n{own}\nexit 0", self.word(path));
    self.run(&script).await.map(drop)
  }

  /// Fails rather than replace something.
  pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
    check_name(name_of(to))?;
    let script = format!(
      "if [ -e {to} ] || [ -L {to} ]; then echo \"There already is something with that name\" >&2; exit 1; fi
mv {from} {to}",
      from = self.word(from),
      to = self.word(to),
    );
    self.run(&script).await.map(drop)
  }

  /// Delete files and folders with all that is in them.
  pub async fn remove(&self, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
      return Ok(());
    }
    for path in paths {
      check_name(name_of(path))?;
      if path.split('/').any(|part| part == "..") {
        bail!("{path} doesn't say clearly what to delete");
      }
    }
    let words: Vec<String> = paths.iter().map(|path| self.word(path)).collect();
    self.run(&format!("rm -rf {}", words.join(" "))).await.map(drop)
  }

  /// Copy a file or folder of this computer into `folder`, replacing files
  /// that have the same names.
  pub async fn upload(&self, source: PathBuf, folder: &str) -> Result<()> {
    let name = source.file_name().context("This can't be copied")?;
    let name = name.to_string_lossy().into_owned();
    check_name(&name)?;
    let archive = tokio::task::spawn_blocking({
      let name = name.clone();
      move || -> Result<File> {
        let mut archive = tar::Builder::new(tempfile::tempfile()?);
        archive.follow_symlinks(false);
        if source.is_dir() {
          archive.append_dir_all(&name, &source)
        } else {
          File::open(&source).and_then(|mut file| archive.append_file(&name, &mut file))
        }
        .with_context(|| format!("reading {}", source.display()))?;
        rewound(archive.into_inner()?)
      }
    });
    self.unpack(archive.await??, folder).await?;
    let own = self.give_to_folder(&join(folder, &name), folder);
    // It is there already, and only a running container can do more.
    self.run(&format!("{own}; exit 0")).await.ok();
    Ok(())
  }

  /// Copy a file or folder into `folder` of this computer, and return where
  /// it is there. Nothing is replaced.
  pub async fn download(&self, path: &str, folder: PathBuf) -> Result<PathBuf> {
    let archive = self.pack(path).await?;
    let name = name_of(path).to_string();
    let unpack = move || -> Result<PathBuf> {
      // Next to where it goes, so that moving it there is one step.
      let staging = tempfile::tempdir_in(&folder).with_context(|| format!("writing to {}", folder.display()))?;
      tar::Archive::new(archive).unpack(staging.path())?;
      let mut unpacked = std::fs::read_dir(staging.path())?;
      let first = unpacked.next().context("There was nothing to copy")??;
      let name = if name.is_empty() {
        first.file_name().to_string_lossy().into_owned()
      } else {
        name
      };
      let target = free_name(&folder, &name);
      std::fs::rename(first.path(), &target)?;
      Ok(target)
    };
    tokio::task::spawn_blocking(unpack).await?
  }

  /// An archive with just `path`, ready to be read.
  async fn pack(&self, path: &str) -> Result<File> {
    let archive = tempfile::tempfile()?;
    match self {
      Self::Container { docker, id } => docker.pack(id, path, &archive).await?,
      Self::Volume { docker, name } => {
        let helper = docker.volume_helper(name).await?;
        docker.pack(&helper, &self.inside(path), &archive).await?;
      }
      Self::Machine { name } => {
        let script = format!(
          "exec tar -C {} -cf - -- {}",
          self.word(&parent(path)),
          shell_quote(name_of(path))
        );
        let (name, output) = (name.clone(), archive.try_clone()?);
        tokio::task::spawn_blocking(move || ColimaClient::pipe_as_root(&name, &script, None, Some(output))).await??;
      }
    }
    rewound(archive)
  }

  async fn unpack(&self, archive: File, folder: &str) -> Result<()> {
    match self {
      Self::Container { docker, id } => docker.unpack(id, folder, archive).await,
      Self::Volume { docker, name } => {
        let helper = docker.volume_helper(name).await?;
        docker.unpack(&helper, &self.inside(folder), archive).await
      }
      Self::Machine { name } => {
        let script = format!("exec tar -C {} -xf -", self.word(folder));
        let name = name.clone();
        tokio::task::spawn_blocking(move || ColimaClient::pipe_as_root(&name, &script, Some(archive), None)).await?
      }
    }
  }

  /// Nobody is looking any more.
  pub async fn close(&self) -> Result<()> {
    match self {
      Self::Volume { docker, name } => docker.close_volume_files(name).await,
      _ => Ok(()),
    }
  }
}

fn rewound(mut file: File) -> Result<File> {
  file.seek(SeekFrom::Start(0))?;
  Ok(file)
}

fn rand_suffix() -> u128 {
  let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
  now.map(|now| now.as_nanos()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn paths_of_a_volume_begin_at_the_volume() {
    let volume = FileHost::Volume {
      docker: DockerClient::new(crate::platform::DockerRuntime::custom("unix:///nowhere")),
      name: "test".into(),
    };
    for path in ["/", "/readme.md", "/data/conf dir/app.toml"] {
      assert_eq!(
        volume.outside(volume.inside(path).trim_end_matches('/')).as_deref(),
        Some(path)
      );
    }
    assert_eq!(volume.inside("/a"), "/data/a");
    assert_eq!(volume.outside("/data").as_deref(), Some("/"));
    assert_eq!(volume.outside("/etc/passwd"), None);
    assert_eq!(volume.outside("/database"), None);
    let machine = FileHost::Machine { name: "test".into() };
    assert_eq!(machine.inside("/etc/hosts"), "/etc/hosts");
    assert_eq!(machine.inside("/"), "/");
    assert_eq!(parent("/etc/nginx/conf.d"), "/etc/nginx");
    assert_eq!(parent("/etc"), "/");
    assert_eq!(parent("/"), "/");
    assert_eq!(join("/", "a"), "/a");
  }

  #[test]
  fn text_is_told_from_the_rest() {
    let contents = |bytes: &[u8], is_cut| FileContents {
      bytes: bytes.to_vec(),
      size: bytes.len() as u64,
      is_cut,
    };
    assert_eq!(contents("hé".as_bytes(), false).text().as_deref(), Some("hé"));
    assert_eq!(contents(&"hé".as_bytes()[..2], true).text().as_deref(), Some("h"));
    assert_eq!(contents(&"hé".as_bytes()[..2], false).text(), None);
    assert_eq!(contents(&[1, 0, 2], false).text(), None);
    assert_eq!(contents(&[], false).text().as_deref(), Some(""));
  }

  #[test]
  fn nothing_is_replaced_by_a_download() {
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(free_name(folder.path(), "a.txt"), folder.path().join("a.txt"));
    std::fs::write(folder.path().join("a.txt"), "").unwrap();
    std::fs::write(folder.path().join("a 2.txt"), "").unwrap();
    assert_eq!(free_name(folder.path(), "a.txt"), folder.path().join("a 3.txt"));
  }

  #[tokio::test]
  async fn unclear_paths_are_not_deleted() {
    let machine = FileHost::Machine {
      name: "dockside-does-not-exist".into(),
    };
    for path in ["/", "", "/etc/..", "/a/../b", "/."] {
      assert!(machine.remove(&[path.into()]).await.is_err(), "{path}");
    }
  }
}
