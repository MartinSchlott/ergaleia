use crate::{Canceller, Error, Result};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum Tool {
    Ffmpeg,
    Ffprobe,
    Magick,
    /// Chrome headless shell. It takes no jobs of its own; see [`Toolbox::screenshot`] and its
    /// neighbours.
    #[cfg_attr(feature = "cli", value(skip))]
    Browser,
    /// The reader for documents, a part of this library. It takes no jobs of its own; see
    /// [`Toolbox::read_document`].
    #[cfg_attr(feature = "cli", value(skip))]
    Reader,
}

impl Tool {
    /// Name of the program without a platform suffix.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
            Tool::Magick => "magick",
            Tool::Browser => "chrome-headless-shell",
            Tool::Reader => "document reader",
        }
    }

    /// The pack that contains the tool. The reader needs none.
    pub fn pack(self) -> Option<Pack> {
        match self {
            Tool::Ffmpeg | Tool::Ffprobe => Some(Pack::Media),
            Tool::Magick => Some(Pack::Image),
            Tool::Browser => Some(Pack::Browser),
            Tool::Reader => None,
        }
    }
}

/// Tools that are built, delivered and replaced together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pack {
    /// ffmpeg and ffprobe.
    Media,
    /// ImageMagick.
    Image,
    /// Chrome headless shell, unpacked as Google delivers it.
    Browser,
}

impl Pack {
    pub const ALL: &'static [Pack] = &[Pack::Media, Pack::Image, Pack::Browser];

    pub fn name(self) -> &'static str {
        match self {
            Pack::Media => "media",
            Pack::Image => "image",
            Pack::Browser => "browser",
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
    reader: Option<PathBuf>,
    pub(crate) canceller: Option<Canceller>,
}

#[derive(Debug, Clone)]
enum Source {
    /// The directory of each pack, as `tools/build-*.sh` creates them.
    Packs(Vec<(Pack, PathBuf)>),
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
    /// Uses Ergaleia's own packs. The directory contains `media/`, `image/` and
    /// `browser/`; each may be absent as long as nobody asks for its tools.
    pub fn from_packs(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let root = root
            .canonicalize()
            .map_err(Error::io("open the tool directory", &root))?;
        Ok(Self {
            source: Source::Packs(
                Pack::ALL
                    .iter()
                    .map(|p| (*p, root.join(p.name())))
                    // The confinement knows only real paths. A missing pack may stay as it is.
                    .map(|(p, dir)| (p, dir.canonicalize().unwrap_or(dir)))
                    .collect(),
            ),
            reader: None,
            canceller: None,
        })
    }

    /// Uses packs that lie in different places, for example one directory per version. Packs that
    /// are not named are missing.
    pub fn from_pack_dirs(dirs: impl IntoIterator<Item = (Pack, PathBuf)>) -> Result<Self> {
        let dirs = dirs.into_iter().map(|(pack, dir)| {
            let found = dir.canonicalize();
            Ok((
                pack,
                found.map_err(Error::io("open the tool directory", dir))?,
            ))
        });
        Ok(Self {
            source: Source::Packs(dirs.collect::<Result<_>>()?),
            reader: None,
            canceller: None,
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
            reader: None,
            canceller: None,
        }
    }

    /// Lets one [`Canceller`] stop every job of this toolbox, also those that [`Toolbox::probe`],
    /// [`Toolbox::preview`] and [`Toolbox::capabilities`] start internally.
    pub fn cancelled_by(mut self, canceller: Canceller) -> Self {
        self.canceller = Some(canceller);
        self
    }

    /// Names the program that reads documents, for callers that cannot call
    /// [`document_worker`](crate::document_worker) themselves. It must be one that does, for example
    /// the `ergaleia` command line program.
    pub fn document_reader(mut self, program: impl Into<PathBuf>) -> Self {
        self.reader = Some(program.into());
        self
    }

    pub fn has(&self, tool: Tool) -> bool {
        self.locate(tool).is_ok()
    }

    pub(crate) fn locate(&self, tool: Tool) -> Result<Located> {
        let Some(needed) = tool.pack() else {
            let program = self.reader.clone().or_else(crate::document::this_program);
            let program = program.and_then(|p| p.canonicalize().ok());
            let program = program.ok_or_else(|| Error::ToolMissing {
                tool,
                searched: "this program does not call ergaleia::document_worker at its start"
                    .into(),
            })?;
            return Ok(Located {
                read_roots: vec![program.clone()],
                program,
                magick_config: None,
            });
        };
        let file = format!("{}{}", tool.name(), std::env::consts::EXE_SUFFIX);
        match &self.source {
            Source::Packs(dirs) => {
                let missing = || Error::ToolMissing {
                    tool,
                    searched: format!("pack {:?} is not installed", needed.name()),
                };
                let (_, pack) = dirs
                    .iter()
                    .find(|(p, _)| *p == needed)
                    .ok_or_else(missing)?;
                let pack = pack.clone();
                let program = match tool {
                    Tool::Browser => pack.join(file),
                    _ => pack.join("bin").join(file),
                };
                if !program.is_file() {
                    return Err(missing());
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
