use crate::{Error, Result};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum Tool {
    Ffmpeg,
    Ffprobe,
    Magick,
}

impl Tool {
    /// Name of the program without a platform suffix.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
            Tool::Magick => "magick",
        }
    }

    fn pack(self) -> &'static str {
        match self {
            Tool::Ffmpeg | Tool::Ffprobe => "media",
            Tool::Magick => "image",
        }
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Where the tools come from. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Toolbox {
    source: Source,
}

#[derive(Debug, Clone)]
enum Source {
    /// A directory with the packs `media` and `image`, as `tools/build-*.sh` creates them.
    Packs(PathBuf),
    /// Programs installed on this machine.
    Installed(Vec<PathBuf>),
}

/// One tool, ready to be started.
#[derive(Debug, Clone)]
pub(crate) struct Located {
    pub program: PathBuf,
    /// Directories the tool must read to work at all: its pack, or its installed libraries.
    pub read_roots: Vec<PathBuf>,
    pub magick_config: Option<PathBuf>,
}

impl Toolbox {
    /// Uses Ergaleia's own packs. The directory contains `media/` and `image/`; either may be
    /// absent as long as nobody asks for its tools.
    pub fn from_packs(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let root = root
            .canonicalize()
            .map_err(Error::io("open the tool directory", &root))?;
        Ok(Self {
            source: Source::Packs(root),
        })
    }

    /// Uses the tools found in `PATH`.
    pub fn installed() -> Self {
        let dirs = std::env::var_os("PATH")
            .map(|p| {
                std::env::split_paths(&p)
                    .filter(|d| d.is_absolute())
                    .collect()
            })
            .unwrap_or_default();
        Self {
            source: Source::Installed(dirs),
        }
    }

    pub fn has(&self, tool: Tool) -> bool {
        self.locate(tool).is_ok()
    }

    pub(crate) fn locate(&self, tool: Tool) -> Result<Located> {
        let file = format!("{}{}", tool.name(), std::env::consts::EXE_SUFFIX);
        match &self.source {
            Source::Packs(root) => {
                let pack = root.join(tool.pack());
                let program = pack.join("bin").join(file);
                if !program.is_file() {
                    return Err(Error::ToolMissing {
                        tool,
                        searched: format!("pack {:?} is not installed", tool.pack()),
                    });
                }
                let config = pack.join("config");
                Ok(Located {
                    program,
                    magick_config: (tool == Tool::Magick && config.is_dir()).then_some(config),
                    read_roots: vec![pack],
                })
            }
            Source::Installed(dirs) => {
                let program = dirs
                    .iter()
                    .map(|d| d.join(&file))
                    .find_map(|p| p.canonicalize().ok().filter(|p| p.is_file()))
                    .ok_or_else(|| Error::ToolMissing {
                        tool,
                        searched: "not found in PATH".into(),
                    })?;
                Ok(Located {
                    read_roots: installed_roots(&program),
                    program,
                    magick_config: None,
                })
            }
        }
    }
}

/// Package managers spread a program's libraries over their whole prefix. Only the parts that
/// hold software are opened, not `var`, where databases and logs live.
fn installed_roots(program: &Path) -> Vec<PathBuf> {
    for prefix in ["/opt/homebrew", "/usr/local", "/opt/local"] {
        if program.starts_with(prefix) {
            return ["Cellar", "opt", "lib", "libexec", "share", "etc/fonts"]
                .iter()
                .map(|part| Path::new(prefix).join(part))
                .chain(program.parent().map(Path::to_path_buf))
                .collect();
        }
    }
    program
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect()
}
