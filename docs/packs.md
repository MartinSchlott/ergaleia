# Tool packs for macOS on Apple silicon

Programs for [Ergaleia](https://github.com/MartinSchlott/ergaleia), built from unchanged sources by
[`tools/build-macos-arm64.sh`](https://github.com/MartinSchlott/ergaleia/blob/main/tools/build-macos-arm64.sh). They need
macOS 13 or newer and nothing else.

| File | Contents |
|---|---|
| `media.tar.xz` | ffmpeg and ffprobe 9.1 with x264, libvpx, opus, freetype, harfbuzz, fribidi, libass |
| `image.tar.xz` | ImageMagick 7.1.2-38 with libjpeg-turbo, libpng, libwebp, freetype |
| `media-source.tar`, `image-source.tar` | the complete sources of each pack, with the build script |
| `SHA256SUMS` | checksums |

**Licences.** `media.tar.xz` is under the GNU General Public License, version 2 or later, because it contains x264. `image.tar.xz` is under the
ImageMagick licence. The texts of all components are in each pack under `licenses/`. Ergaleia's own code is under the MIT licence and only
starts these programs.

**Use.** Unpack both into one directory and name it with `--tools` or `ERGALEIA_TOOLS`:

```bash
mkdir packs && tar -xf media.tar.xz -C packs && tar -xf image.tar.xz -C packs
ergaleia --tools packs capabilities
```

- The programs are not signed by a registered developer. If a browser downloaded the files, macOS may refuse to start them; files
  fetched with `curl` do not carry that mark.
- The browser is not part of this: `tools/fetch-browser-macos-arm64.sh` fetches it from Google.
