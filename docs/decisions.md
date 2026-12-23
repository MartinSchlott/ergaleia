# Decisions

What we do, why, and what we rejected. If a reason no longer holds, the decision may be reopened.

## Shape

### Raw arguments instead of an API per editing step
Models and people know ffmpeg's arguments. A `trim()` or `crop()` of our own would be more work and
could do less. For the same reason `probe` returns ffprobe's own JSON.

### Separate programs, never linked
ffmpeg and its codecs are under the GPL in our build. Starting it as a separate program with ordinary
arguments keeps the licences apart. A crash in a decoder also cannot take the caller with it.

### Synchronous library
A job is a process plus two reader threads. Making the library async would tie it to a runtime
that the command line program does not need. Async callers use a blocking thread.

### Percentages are left to the caller
ffmpeg reports how much it has written, not how much there will be. Guessing from the input is wrong for
cuts, speed changes and several inputs.

## Safety

### The operating system confines the tool; arguments are not checked
A playlist, file list or symbolic link with a harmless name can point anywhere, and ImageMagick reads
names from files. Only the tool itself sees that, so a check of arguments protects nobody. It
would also refuse correct jobs, for example a caption that starts with `/` or `https://`. Instead,
failures caused by the confinement get a hint that says what to do.

The profile was found by starting from "nothing" and adding what the tests need. The hardware
encoders talk to a few system services; those are listed by name.

### No confinement is an explicit choice
Where confinement is not implemented, a job fails unless the caller asks for `Confinement::Off`.
A silent fallback would let callers believe in a protection that is not there.

### A guard process ends the tool
ffmpeg keeps running when the process that started it is killed (measured, also with progress output).
Each job therefore runs below a small shell script that waits on a pipe from the caller.
When the caller disappears, the pipe closes and the script kills the job's process group. A shell is
on every Unix system, so the library needs no helper program next to it.

### The environment is built, not inherited
A long-lived service has the environment of whoever started it. ffmpeg even writes log files when
`FFREPORT` is set.

### Cancelling kills at once
A polite request would let ffmpeg finish the file properly, but a cancelled result is deleted anyway.

### Declared outputs
Only declared files are checked and cleaned up; finding outputs in the arguments would be guesswork. A
file that existed before is never deleted: if a job fails early, the old content is still intact.

## Tool builds

### Our own builds
- One build of ffmpeg and ffprobe with known features, the same on every machine.
- The official "portable" ImageMagick for macOS needs a library from Homebrew and does not start without it.

### ffmpeg with x264, under the GPL
Commands written by models use `-c:v libx264 -crf` by habit, and quality does not depend on the graphics
hardware. The duties, licence texts and matching source, are of the same kind as for an LGPL build.
The script therefore packs the sources next to each pack. H.264 and AAC patents must be looked at
before the first public release.

### ffmpeg without network support
A confined tool has no network anyway. Leaving the code out also protects where confinement is off.

### Versions and hashes in one lock file
`tools/sources.lock` pins every source by SHA-256. The hashes were recorded at the first download over
HTTPS; signatures of the projects were not checked. The check already paid off: the server for
x264 once answered with a web page for bots instead of the archive.

### Isolated from Homebrew
`--disable-autodetect`, a private pkg-config path and a check of the finished programs. Otherwise the build
picks up whatever is installed and works only on the machine that built it. The script also refuses programs
that contain local directory names.

### Left out for now
- HEIC, AVIF and TIFF in ImageMagick. HEIC needs further libraries and a look at patents.
- A software AV1 decoder (dav1d). It needs the build tool Meson. Macs before the M3 cannot decode AV1
  in hardware, so such files fail there.
- FreeType's support for Apple's HVF fonts. Its library does not exist on macOS 13.
