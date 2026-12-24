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

### Links in the working directory are refused
Every file that the library itself opens, reports or deletes must lie in the working directory without
passing a symbolic link. The confinement binds the tools, not the library.

## Browser

### Chrome headless shell, controlled directly
It is the smallest official Chrome. Its DevTools protocol is JSON over a pipe, which needs neither Node nor a
driver library. A pipe instead of a port: nobody else can control the browser, and Chrome ends by itself
when the pipe closes, even after a crash of the caller (tested by killing it).

### Chrome keeps its own sandbox
It does not start inside `sandbox-exec`, and switching it off would expose the user to malicious pages. So the
restrictions are of another kind: we serve the files, and we make the connections.

### A local page comes from an invented web address
Pages from `file://` have no origin in Chrome, so script modules, `fetch` and fonts fail. Authors do not
expect that, and AI authors use modules all the time. The working directory therefore appears as
`https://page.invalid/`, a name that cannot exist, and we answer each request ourselves after checking the
name. `file://` is refused completely.

### All connections go through our own proxy
A check of addresses in the page is not enough: a public name can lead to this machine, and WebSockets, workers
and frames open connections past such checks. Chrome gets a small SOCKS5 server as its only way out. It
resolves the name itself and connects to exactly the address it has checked. WebRTC, which would send
packets past a proxy, is limited to it by a switch. A consequence: a system-wide proxy is not used.

### Local addresses only on request
A page or its caller could otherwise reach services that trust everybody who can connect. Looking at one's own
app under development is a main use, so there is a switch, off by default.

### The page's clock is replaced
Moving only the animations left everything driven by timers wrong by up to 814 pixels in our
measurements. With the clock replaced, positions are exact to a fraction of a pixel. Three traps, each covered by
a test:

- With several browsers, each must go through **every** frame and take pictures only of its own. Scripts often
  depend on what they did in the frame before.
- The clock must stand still from the first moment. Short animations otherwise end while the page loads.
- When an animation ends, the page must hear of it before the picture is taken, or its next movement is late.

### Pictures reach ffmpeg through a named pipe
Its standard input belongs to the guard, and files would need gigabytes for a longer film.

### ProRes 4444 for transparent films
ffmpeg drops the transparency of WebM input without a word. Models do not know this. ProRes works without
special arguments, at the price of large files.

### Colours are marked as BT.709
ffmpeg would convert with the matrix of old television and not say so in the file; players then show
slightly wrong colours.

### Text of pages as Markdown
Models read it well, and it is far shorter than HTML. Invisible elements and passwords are left out.

## Tool builds

### Our own builds
- One build of ffmpeg and ffprobe with known features, the same on every machine.
- The official "portable" ImageMagick for macOS needs a library from Homebrew and does not start without it.

### ffmpeg with x264, under the GPL
Commands written by models use `-c:v libx264 -crf` by habit, and quality does not depend on the graphics
hardware. The duties, licence texts and matching source, are of the same kind as for an LGPL build.
The script therefore packs the sources next to each pack. Patents on H.264 and AAC are a
separate matter that these licences do not settle.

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

### Documents: text and pictures together
Many models can look at a picture. That covers scans, drawings and tables, which text alone gets wrong. The
text is always complete because it is cheap; pictures come on request because a hundred of them are not.
The answer names the pages where one is worthwhile, so that nobody takes a poor text for the whole page.

### hayro for PDF files
One Rust library delivers both the pictures and each character with its place. Compared with PDFium, the
pictures of our samples showed no visible difference, and with our own spacing fewer words were glued together.
PDFium would be one more library to deliver.

A PDF contains placed characters, not words. **Gaps are measured from a character's width, never from its
ink.** The first attempts used the ink and turned "1.250,00" into "1 .250,00", because a "1" is narrower than
its place. A wrong number is worse than none: keep `numbers_arrive_unchanged` in `tests/documents.rs`.

### Word, PowerPoint and Excel without an office program
LibreOffice would draw pages, but is a download of about 300 MB. The files are archives of XML, and what a model
needs, text, tables, notes and pictures, can be read directly. Pages of a Word file are never claimed: each
program breaks them differently. `roxmltree` refuses document type declarations, so entities that multiply are no danger.

Word and PowerPoint are read by our own code because what matters is in the details: numbers of headings and lists are
**not stored** in a Word file and must be counted, or "see 3.2" leads nowhere; "1 over 2" must not become "12"; deleted
text must not come back. Excel is read by `calamine`. Its values are given as stored, because that is exact and
does not depend on the language of the author.

Hidden text is left out, because nobody who looks at the document sees it, and it is a way to give a model instructions.

### Slides become web pages, and the browser photographs them
A slide says where most things are, how large and in which colour. That can be written as HTML and SVG, and the browser is there anyway. The process that reads
the file only writes the page; the browser only sees the page. It has no network, and the page forbids scripts, so a text cannot become a program.

The result is a likeness. PowerPoint breaks lines while showing them, often in fonts that this machine lacks; replacements are scaled to a similar width. What
cannot be drawn is a labelled box and a warning, never a gap. Charts are shown as tables of their data: a chart that is slightly wrong would look as
trustworthy as a right one.

Without the browser, the text still arrives, with a warning. Only who asks for pictures gets an error.

### Documents are read by a second process of the same program
Documents come from strangers. A 6 KB file can unpack to 3.6 GB, and a 3 KB file can keep a program busy for
years. The second process is confined like the other tools, has a time limit, and ends itself above 3 GB,
because macOS does not enforce such a limit. Starting the own program again avoids delivering another
one; the price is the call to `document_worker` at the start of `main`. Without that call reading is
refused, since the program would otherwise be started as something else.

### Left out for now
- HEIC, AVIF and TIFF in ImageMagick. HEIC needs further libraries and a look at patents.
- A software AV1 decoder (dav1d). It needs the build tool Meson. Macs before the M3 cannot decode AV1
  in hardware, so such files fail there.
- FreeType's support for Apple's HVF fonts. Its library does not exist on macOS 13.
