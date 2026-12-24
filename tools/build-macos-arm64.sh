#!/bin/bash
# Builds the tool packs for macOS ARM64 from the pinned sources in sources.lock.
#
#   tools/build-macos-arm64.sh            build everything into tools/dist/
#
# Needs Xcode's command line tools, cmake, ninja and pkg-config. Nothing from Homebrew ends up in
# the result; the script checks that at the end. Reasons for the choices: docs/decisions.md.
set -euo pipefail

T="$(cd "$(dirname "$0")" && pwd)"
B=$T/build          # sources and intermediate results
P=$B/prefix         # static libraries, only for this build
D=$T/dist/macos-arm64
J=4                 # per component; several components build at once
export MACOSX_DEPLOYMENT_TARGET=13.0
export PKG_CONFIG_LIBDIR=$P/lib/pkgconfig PKG_CONFIG_PATH=
# Search paths come from the environment, not from configure flags: ffmpeg stores its flags in the
# binary, and local directory names do not belong in a published file.
export CPATH=$P/include LIBRARY_PATH=$P/lib

mkdir -p "$B/downloads" "$B/log"
rm -rf "$B/src" "$P" "$D"
mkdir -p "$B/src" "$P" "$D"

fetch() { # name sha256 url
  local file=$B/downloads/$1-$2.tar
  if [ ! -f "$file" ]; then
    curl -fsSL --retry 3 -o "$file.part" "$3"
    echo "$2  $file.part" | shasum -a 256 -c - >/dev/null || {
      echo "$1: SHA-256 differs from sources.lock; received $(file -b "$file.part" | cut -c1-60) from $3" >&2
      echo "Some servers answer with a bot check instead. Then save the file by hand as $file" >&2
      return 1; }
    mv "$file.part" "$file"
  fi
  mkdir "$B/src/$1"
  tar xf "$file" -C "$B/src/$1" --strip-components 1
}

logged() { # name function
  if "$2" >"$B/log/$1.log" 2>&1; then echo "$1 done after ${SECONDS}s"; else
    echo "$1 FAILED, see $B/log/$1.log" >&2; tail -15 "$B/log/$1.log" >&2; return 1; fi
}

parallel() { # each argument is one shell command; fails if any of them fails
  local pids=() failed=0 c p
  for c in "$@"; do ( eval "$c" ) & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || failed=1; done
  return $failed
}

cm() { # source-dir extra-options...
  local src=$1; shift
  cmake -S "$src" -B "$src/build-static" -G Ninja -DCMAKE_INSTALL_PREFIX="$P" -DCMAKE_BUILD_TYPE=Release \
    -DBUILD_SHARED_LIBS=OFF -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_PREFIX_PATH="$P" -DCMAKE_IGNORE_PREFIX_PATH=/opt/homebrew "$@"
  ninja -C "$src/build-static" -j$J install
}

# In bash, `set -e` is ignored inside functions called from a condition, so steps are chained.
x264() { cd "$B/src/x264" && ./configure --prefix="$P" --enable-static --disable-cli --enable-pic && make -j$J && make install; }
# libvpx stores its configure line in the library, hence the neutral prefix. DIST_DIR is where it goes.
libvpx() {
  cd "$B/src/libvpx" && ./configure --prefix=/opt/ergaleia --disable-examples --disable-tools \
    --disable-docs --disable-unit-tests --enable-vp9-highbitdepth --enable-pic &&
    make -j$J && make install DIST_DIR="$P" && sed -i '' "s#^prefix=.*#prefix=$P#" "$P/lib/pkgconfig/vpx.pc"
}
opus() { cd "$B/src/opus" && ./configure --prefix="$P" --disable-shared --disable-doc --disable-extra-programs && make -j$J && make install; }
# Only the library: the manual pages of its programs would need help2man.
fribidi() { cd "$B/src/fribidi" && ./configure --prefix="$P" --disable-shared --disable-docs && make -j$J SUBDIRS="gen.tab lib" && make SUBDIRS="gen.tab lib" install; }
# HVF: a font format of newer macOS versions; its library is missing on the oldest one we support.
freetype() { cm "$B/src/freetype" -DFT_DISABLE_HARFBUZZ=ON -DFT_DISABLE_ZLIB=ON -DFT_DISABLE_PNG=ON -DFT_DISABLE_BROTLI=ON -DFT_DISABLE_BZIP2=ON -DFT_DISABLE_HVF=ON; }
harfbuzz() { cm "$B/src/harfbuzz" -DHB_HAVE_FREETYPE=ON -DHB_BUILD_SUBSET=OFF; }
libass() { cd "$B/src/libass" && ./configure --prefix="$P" --disable-shared --disable-fontconfig --disable-asm && make -j$J && make install; }
jpeg() { cm "$B/src/libjpeg-turbo" -DENABLE_SHARED=OFF -DWITH_TURBOJPEG=OFF; }
# macOS has zlib but no zlib.pc, so the requirement is dropped and -lz passed where it is needed.
png() { cm "$B/src/libpng" -DPNG_SHARED=OFF -DPNG_FRAMEWORK=OFF -DPNG_TESTS=OFF -DPNG_TOOLS=OFF && sed -i '' 's/^Requires.*zlib.*//' "$P/lib/pkgconfig/libpng16.pc"; }
webp() { cm "$B/src/libwebp" -DWEBP_BUILD_CWEBP=OFF -DWEBP_BUILD_DWEBP=OFF -DWEBP_BUILD_GIF2WEBP=OFF -DWEBP_BUILD_IMG2WEBP=OFF -DWEBP_BUILD_VWEBP=OFF -DWEBP_BUILD_WEBPINFO=OFF -DWEBP_BUILD_WEBPMUX=OFF -DWEBP_BUILD_EXTRAS=OFF -DWEBP_BUILD_ANIM_UTILS=OFF; }

ffmpeg() {
  cd "$B/src/ffmpeg" && ./configure --prefix=/opt/ergaleia --pkg-config-flags=--static \
    --disable-shared --enable-static --disable-doc --disable-debug --disable-ffplay \
    --disable-autodetect --disable-network \
    --enable-gpl --enable-libx264 --enable-libvpx --enable-libopus \
    --enable-libfreetype --enable-libharfbuzz --enable-libfribidi --enable-libass \
    --enable-videotoolbox --enable-audiotoolbox --enable-zlib --extra-libs=-lc++ &&
    make -j8 && mkdir -p "$D/media/bin" && cp ffmpeg ffprobe "$D/media/bin/"
}

# The path of rm ends up in delegates.xml, and the one found first may exist on this machine only.
imagemagick() {
  cd "$B/src/imagemagick" && ./configure --prefix=/opt/ergaleia --disable-shared --enable-static \
    --disable-openmp --disable-installed --without-modules --without-x --without-perl \
    --without-magick-plus-plus --disable-docs --with-freetype --with-jpeg --with-png --with-webp \
    --without-fontconfig --without-xml --without-lzma --without-bzlib --without-zip --without-zstd \
    --without-raw --without-heic --without-openjp2 --without-lcms --without-tiff --without-djvu \
    --without-openexr --without-pango --without-raqm --without-jbig --without-jxl --without-gslib \
    RMDelegate=/bin/rm LIBS="-lsharpyuv -lz" && make -j$J && make install DESTDIR="$B/im-root" &&
    mkdir -p "$D/image/bin" "$D/image/config" && cp "$B/im-root/opt/ergaleia/bin/magick" "$D/image/bin/" &&
    cp "$B"/im-root/opt/ergaleia/etc/ImageMagick-7/*.xml "$D/image/config/" &&
    cp "$T/magick-type-macos.xml" "$D/image/config/type.xml"
}

# The names of this machine's user do not belong in a published file.
archive() { tar --uid 0 --gid 0 --uname root --gname wheel "$@"; }

version() { awk -v n="$1" '$1==n{print $2}' "$T/sources.lock"; }

finish_pack() { # pack component...
  local pack=$1 c f; shift
  mkdir -p "$D/$pack/licenses"
  for c in "$@"; do
    for f in "$B/src/$c"/{COPYING*,LICENSE*,LICENCE*,PATENTS,NOTICE,AUTHORS,OFL.txt,docs/FTL.TXT,docs/GPLv2.TXT}; do
      [ -f "$f" ] && { mkdir -p "$D/$pack/licenses/$c"; cp "$f" "$D/$pack/licenses/$c/"; }
    done
    [ -d "$D/$pack/licenses/$c" ] || { echo "$c: no licence text found" >&2; return 1; }
    echo "$c $(version "$c")"
  done >"$D/$pack/COMPONENTS"
  for f in "$D/$pack"/bin/*; do
    strip -x "$f"
    codesign --force --sign - "$f"
    if otool -L "$f" | tail -n +2 | grep -vE '^\s+(/System/Library|/usr/lib)/'; then echo "$f needs a library that macOS does not have" >&2; return 1; fi
    if strings - "$f" | grep -F "$T"; then echo "$f contains a local path" >&2; return 1; fi
  done
  if grep -rlaF -e "$HOME" "$D/$pack"; then echo "$pack contains a path of this machine" >&2; return 1; fi
  archive -C "$D" -cJf "$D/$pack.tar.xz" "$pack"
  # The GPL asks for the complete matching source, build instructions included.
  local s=$B/$pack-source; rm -rf "$s"; mkdir -p "$s"
  for c in "$@"; do cp "$B/downloads/$c-"*.tar "$s/$c.tar"; done
  cp "$T/sources.lock" "$T/build-macos-arm64.sh" "$T/magick-type-macos.xml" "$s/"
  archive -C "$B" -cf "$D/$pack-source.tar" "$pack-source"
}

fetches=()
while read -r name _ hash url; do
  case $name in ''|\#*) continue;; esac
  fetches+=("fetch $name $hash '$url'")
done <"$T/sources.lock"
parallel "${fetches[@]}"; echo "sources ready after ${SECONDS}s"

parallel "logged x264 x264" "logged libvpx libvpx" "logged opus opus" "logged fribidi fribidi" \
  "logged freetype freetype && logged harfbuzz harfbuzz" "logged jpeg jpeg && logged png png && logged webp webp"
logged libass libass
parallel "logged ffmpeg ffmpeg" "logged imagemagick imagemagick"
parallel "finish_pack media ffmpeg x264 libvpx opus freetype harfbuzz fribidi libass" \
  "finish_pack image imagemagick libjpeg-turbo libpng libwebp freetype"
(cd "$D" && shasum -a 256 *.tar* >SHA256SUMS)
echo "packs ready after ${SECONDS}s"; ls -l "$D"
