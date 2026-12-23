use crate::toolbox::Located;
use crate::Result;
use std::ffi::OsString;
use std::path::Path;

/// How far a tool can reach.
///
/// Arguments cannot be checked instead: a playlist or a file list with a harmless name may point
/// anywhere, and only the tool itself reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Confinement {
    /// The operating system lets the tool read and write only the working directory, a private
    /// temporary directory, its own files and the system's libraries and fonts. No network.
    /// Fails with [`Error::ConfinementUnavailable`] where that is not implemented (anything but
    /// macOS so far) instead of silently running without it.
    #[default]
    WorkingDirectory,
    /// The tool can do whatever the calling user can.
    Off,
}

#[cfg(target_os = "macos")]
const PROFILE: &str = include_str!("confine-macos.sb");

/// The command line that starts `program` confined, without the tool's own arguments.
#[cfg(target_os = "macos")]
pub(crate) fn command(tool: &Located, cwd: &Path, temp: &Path) -> Result<Vec<OsString>> {
    let mut profile = String::from(PROFILE);
    let mut line: Vec<OsString> = vec!["/usr/bin/sandbox-exec".into()];
    let mut define = |name: &str, path: &Path| {
        let mut value = OsString::from(format!("{name}="));
        value.push(path);
        line.push("-D".into());
        line.push(value);
    };
    define("TOOL", &tool.program);
    define("WORK", cwd);
    define("TEMP", temp);
    for (i, root) in tool.read_roots.iter().enumerate() {
        define(&format!("ROOT{i}"), root);
        profile.push_str(&format!(
            "(allow file-read* (subpath (param \"ROOT{i}\")))\n\
             (allow file-read-metadata (path-ancestors (param \"ROOT{i}\")))\n"
        ));
    }
    line.push("-p".into());
    line.push(profile.into());
    line.push(tool.program.clone().into());
    Ok(line)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn command(_: &Located, _: &Path, _: &Path) -> Result<Vec<OsString>> {
    Err(crate::Error::ConfinementUnavailable)
}

/// Explains a failure that the confinement probably caused. The tools themselves only say
/// "Operation not permitted" or, for the network, something less helpful.
pub(crate) fn hint(message: &str, args: &[OsString]) -> Option<String> {
    let address = args.iter().any(|a| {
        let a = a.to_string_lossy();
        ["http://", "https://", "rtmp://", "rtsp://", "ftp://"]
            .iter()
            .any(|p| a.starts_with(p))
    });
    if address {
        return Some(
            "tools have no network access; put the file into the working directory first".into(),
        );
    }
    message.contains("Operation not permitted").then(|| {
        "the tool may only use files inside the working directory; use relative names and copy \
         other files there first"
            .into()
    })
}
