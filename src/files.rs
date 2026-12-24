//! Names inside the working directory.
//!
//! The confinement binds the tools, not this library. Every file the library itself looks at,
//! reports or deletes for a job therefore passes through [`inside`].

use crate::{Error, Result};
use std::path::{Component, Path, PathBuf};

/// Resolves a relative name to a path inside `dir`, which must already be canonical. The last
/// component need not exist. Refuses `..`, absolute names and symbolic links.
pub(crate) fn inside(dir: &Path, name: &str) -> Result<PathBuf> {
    let refuse = |why: &str| Err(Error::InvalidRequest(format!("file name {name:?} {why}")));
    let relative = Path::new(name);
    let mut path = dir.to_path_buf();
    let mut parts = 0;
    for part in relative.components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(p) => path.push(p),
            _ => return refuse("must be relative to the working directory, without `..`"),
        }
        parts += 1;
        if path.is_symlink() {
            return refuse("is or passes through a symbolic link");
        }
    }
    if parts == 0 {
        return refuse("is empty");
    }
    Ok(path)
}

/// Writes a file in one step, so that nobody finds half of it.
pub(crate) fn write_whole(target: &Path, data: &[u8], overwrite: bool) -> Result<()> {
    let write = || {
        let mut file = tempfile::NamedTempFile::new_in(target.parent().expect("is a file"))?;
        std::io::Write::write_all(&mut file, data)?;
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
        file.as_file().set_permissions(mode)?;
        match overwrite {
            true => file.persist(target),
            false => file.persist_noclobber(target),
        }
        .map_err(|e| e.error)
    };
    write().map(drop).map_err(Error::io("write", target))
}

/// A file name as an ffmpeg input. Without the prefix, `a:b.mp4` would be read as protocol `a`
/// and `-x.mp4` as an option.
pub(crate) fn as_ffmpeg_url(name: &str) -> String {
    format!("file:{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(inside(&root, "./a/b.mp4").unwrap(), root.join("a/b.mp4"));
        for bad in ["", ".", "..", "../x", "a/../../x", "/etc/passwd"] {
            assert!(inside(&root, bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
        assert!(inside(&root, "link").is_err());
        assert!(inside(&root, "link/passwd").is_err());
    }
}
