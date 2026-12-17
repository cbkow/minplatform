#!/bin/zsh
# The family's macOS FFmpeg (canon row 187, revised 2026-11-08): FFmpeg n${FFMPEG_VERSION} from source with the three local
# patches QCView carries (tools/ffmpeg/patches: 0001 DNxHR 444 adaptive colour transform, 0002 MXF RGBA range, 0003 ProRes RAW
# Bayer patterns), shared, into the gitignored external/ffmpeg/macos-arm64. Homebrew's stock build lost the patches (the
# Avid DNxHR 444 speckle, the RGB MXF range). Decoders only beyond FFmpeg's own: dav1d (static, from source) for software AV1 — the
# player encodes nothing — plus libsrt (static, over static mbedTLS for the passphrase's AES) for the live srt:// input
# (2026-11-09: the first build left it out; QCView's recipe, dependencies.md §2). Run from the repo root:  zsh tools/ffmpeg/build-macos.sh
set -euo pipefail
ROOT="$PWD"; source "$ROOT/tools/ffmpeg/ffmpeg.pin"
SRC="$ROOT/external/ffmpeg/src-$FFMPEG_VERSION"; PREFIX="$ROOT/external/ffmpeg/macos-arm64"
DEPS="$ROOT/external/ffmpeg/deps-macos-arm64"; NCPU="$(sysctl -n hw.ncpu)"
CM=(-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$DEPS" -DCMAKE_PREFIX_PATH="$DEPS" -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 -DCMAKE_OSX_ARCHITECTURES=arm64)
if [ ! -f "$DEPS/lib/libsrt.a" ]; then
  mkdir -p "$ROOT/external/ffmpeg/deps-src" && cd "$ROOT/external/ffmpeg/deps-src"
  [ -d mbedtls ] || { curl -sL -o mbedtls.tar.bz2 "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-$MBEDTLS_VERSION/mbedtls-$MBEDTLS_VERSION.tar.bz2" && tar xjf mbedtls.tar.bz2 && mv "mbedtls-$MBEDTLS_VERSION" mbedtls && rm mbedtls.tar.bz2; }
  cmake -S mbedtls -B mbedtls/build "${CM[@]}" -DENABLE_TESTING=OFF -DENABLE_PROGRAMS=OFF > /dev/null && cmake --build mbedtls/build -j"$NCPU" > /dev/null && cmake --install mbedtls/build > /dev/null
  [ -d srt ] || git clone -q --depth 1 --branch "v$SRT_VERSION" https://github.com/Haivision/srt.git srt
  cmake -S srt -B srt/build "${CM[@]}" -DENABLE_SHARED=OFF -DENABLE_STATIC=ON -DENABLE_APPS=OFF -DUSE_ENCLIB=mbedtls > /dev/null && cmake --build srt/build -j"$NCPU" > /dev/null && cmake --install srt/build > /dev/null
  # FFmpeg's configure calls plain pkg-config (no --static): fold the mbedTLS archives + libc++ into srt.pc's Libs (QCView's fix-up)
  MBED="$DEPS/lib/libmbedtls.a $DEPS/lib/libmbedx509.a $DEPS/lib/libmbedcrypto.a -lc++"
  for pc in "$DEPS"/lib/pkgconfig/srt.pc "$DEPS"/lib/pkgconfig/haisrt.pc; do sed -i '' -e "s|^Libs: \(.*\)$|Libs: \1 $MBED|" -e 's|^Libs.private:.*$|Libs.private:|' "$pc"; done
  printf '#include <srt/srt.h>\nint main(void){ srt_startup(); srt_cleanup(); return 0; }\n' > $ROOT/external/ffmpeg/deps-src/srt-check.c
  cc $ROOT/external/ffmpeg/deps-src/srt-check.c -o $ROOT/external/ffmpeg/deps-src/srt-check $(PKG_CONFIG_PATH="$DEPS/lib/pkgconfig" pkg-config --cflags --libs srt) && $ROOT/external/ffmpeg/deps-src/srt-check && echo "libsrt $SRT_VERSION + mbedTLS $MBEDTLS_VERSION: links and runs"
fi
if [ ! -f "$DEPS/lib/libdav1d.a" ]; then   # 2026-11-09 (row 248): dav1d from source, static, minos 13.0 — Homebrew's is built for the build machine's OS
  mkdir -p "$ROOT/external/ffmpeg/deps-src" && cd "$ROOT/external/ffmpeg/deps-src"
  [ -d dav1d ] || git clone -q --depth 1 --branch "$DAV1D_VERSION" https://code.videolan.org/videolan/dav1d.git dav1d
  ARCH="-arch arm64 -mmacosx-version-min=13.0"
  rm -rf dav1d/build && meson setup dav1d/build dav1d --prefix="$DEPS" --libdir=lib --buildtype=release --default-library=static \
    -Denable_tools=false -Denable_tests=false -Dc_args="$ARCH" -Dc_link_args="$ARCH" > /dev/null && ninja -C dav1d/build install > /dev/null
fi
# pkg-config sees the deps prefix ONLY: nothing of Homebrew's can be detected (the first builds picked up its dav1d, X11 and xcb)
export PKG_CONFIG_LIBDIR="$DEPS/lib/pkgconfig"; unset PKG_CONFIG_PATH
[ -d "$SRC/.git" ] || git clone -q --depth 1 --branch "n$FFMPEG_VERSION" https://github.com/FFmpeg/FFmpeg.git "$SRC"
cd "$SRC"
git checkout -q -- . && git clean -qfdx
for p in "$ROOT"/tools/ffmpeg/patches/*.patch; do git apply --verbose "$p" 2>&1 | grep -E '^Applied patch' ; done
# every local patch is in the source, or there is no build (the owner, 2026-12-17: "Lets not forget our patches")
PATCHES=("$ROOT"/tools/ffmpeg/patches/*.patch(N)); [ ${#PATCHES} -ge 3 ] || { echo "the local patches are missing" >&2; exit 1; }
for p in $PATCHES; do git apply --check -R "$p" || { echo "not applied: $p" >&2; exit 1; }; done
./configure --prefix="$PREFIX" --enable-shared --disable-static --enable-pthreads \
  --enable-gpl --enable-version3 \
  --enable-videotoolbox --enable-audiotoolbox \
  --enable-libdav1d --enable-libsrt \
  --disable-xlib --disable-libxcb --disable-sdl2 --disable-vdpau \
  --disable-doc --disable-debug --arch=arm64 \
  --extra-cflags="-mmacosx-version-min=13.0" --extra-ldflags="-mmacosx-version-min=13.0" > "$ROOT/external/ffmpeg/configure-macos.log"
make -j"$NCPU" > "$ROOT/external/ffmpeg/make-macos.log" 2>&1
rm -rf "$PREFIX"; make install > /dev/null
if otool -L "$PREFIX"/lib/*.dylib | grep -E '/opt/homebrew|/usr/local'; then echo "a Homebrew library is linked" >&2; exit 1; fi
echo "installed $(grep -o 'n[0-9.]*' "$PREFIX/include/libavutil/ffversion.h" | head -1) → $PREFIX"
