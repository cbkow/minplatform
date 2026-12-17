#!/bin/zsh
# The macOS FFmpeg of an application that ENCODES: the family's source and patches (build-macos.sh) with x264 and x265 (8, 10 and
# 12 bit) linked in, static, at the commits of the Windows build (ffmpeg.pin). It has a folder of its own,
# external/ffmpeg/macos-arm64-encode; the players' build (external/ffmpeg/macos-arm64) is neither used up nor changed.
# Needs build-macos.sh run once before (dav1d, the source). Run from the repo root:  zsh tools/ffmpeg/build-macos-encode.sh
set -euo pipefail
ROOT="$PWD"; source "$ROOT/tools/ffmpeg/ffmpeg.pin"
BASE="$ROOT/external/ffmpeg"; SRC="$BASE/src-$FFMPEG_VERSION-encode"; PREFIX="$BASE/macos-arm64-encode"
DEPS="$BASE/deps-macos-arm64"; ENC="$BASE/deps-macos-arm64-encode"; WORK="$BASE/deps-src"; NCPU="$(sysctl -n hw.ncpu)"
MIN=13.0; FLOOR="-mmacosx-version-min=$MIN"
[ -f "$DEPS/lib/libdav1d.a" ] || { echo "run tools/ffmpeg/build-macos.sh first (dav1d)" >&2; exit 1; }
fetch() { [ -d "$WORK/$1/.git" ] || git clone -q --filter=blob:none "$2" "$WORK/$1"; git -C "$WORK/$1" checkout -q "$3"; }
if [ ! -f "$ENC/lib/libx264.a" ]; then
  fetch x264 "$X264_REPO" "$X264_COMMIT"; cd "$WORK/x264"
  ./configure --prefix="$ENC" --enable-static --enable-pic --disable-cli --disable-lavf --disable-swscale \
    --extra-cflags="$FLOOR" --extra-ldflags="$FLOOR" --extra-asflags="$FLOOR" > "$BASE/x264.log" 2>&1
  make -j"$NCPU" >> "$BASE/x264.log" 2>&1; make install >> "$BASE/x264.log" 2>&1
fi
if [ ! -f "$ENC/lib/libx265.a" ]; then
  fetch x265 "$X265_REPO" "$X265_COMMIT"; cd "$WORK/x265"; git checkout -q -- . ; rm -rf 8bit 10bit 12bit
  sed -i '' '1s/^/#include <cstdint>\
/' source/dynamicHDR10/json11/json11.cpp
  CM=(-G Ninja -DCMAKE_INSTALL_PREFIX="$ENC" -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_DEPLOYMENT_TARGET=$MIN -DCMAKE_OSX_ARCHITECTURES=arm64
      -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DENABLE_SHARED=OFF -DENABLE_CLI=OFF -DENABLE_ALPHA=ON)
  HIGH=(-DHIGH_BIT_DEPTH=ON -DEXPORT_C_API=OFF -DENABLE_HDR10_PLUS=ON)
  { cmake "${CM[@]}" "${HIGH[@]}" -DMAIN12=ON -S source -B 12bit && ninja -C 12bit
    cmake "${CM[@]}" "${HIGH[@]}" -S source -B 10bit && ninja -C 10bit
    cp 12bit/libx265.a libx265_main12.a; cp 10bit/libx265.a libx265_main10.a
    cmake "${CM[@]}" -DEXTRA_LIB="$PWD/libx265_main10.a;$PWD/libx265_main12.a" -DLINKED_10BIT=ON -DLINKED_12BIT=ON -S source -B 8bit && ninja -C 8bit
    mv 8bit/libx265.a 8bit/libx265_main.a
    libtool -static -o 8bit/libx265.a 8bit/libx265_main.a libx265_main10.a libx265_main12.a
    cmake --install 8bit
  } > "$BASE/x265.log" 2>&1
  # FFmpeg's configure calls plain pkg-config: the C++ library goes into Libs
  sed -i '' -e 's|^Libs: \(.*\)$|Libs: \1 -lc++|' -e 's|^Libs.private:.*$|Libs.private:|' "$ENC/lib/pkgconfig/x265.pc"
fi
# the encoders' prefix and dav1d's, nothing of Homebrew's
export PKG_CONFIG_LIBDIR="$ENC/lib/pkgconfig:$DEPS/lib/pkgconfig"; unset PKG_CONFIG_PATH
[ -d "$SRC/.git" ] || git clone -q --depth 1 --branch "n$FFMPEG_VERSION" https://github.com/FFmpeg/FFmpeg.git "$SRC"
cd "$SRC"; git checkout -q -- . && git clean -qfdx
for p in "$ROOT"/tools/ffmpeg/patches/*.patch; do git apply --verbose "$p" 2>&1 | grep -E '^Applied patch'; done
# every local patch is in the source, or there is no build (the owner, 2026-12-17: "Lets not forget our patches")
PATCHES=("$ROOT"/tools/ffmpeg/patches/*.patch(N)); [ ${#PATCHES} -ge 3 ] || { echo "the local patches are missing" >&2; exit 1; }
for p in $PATCHES; do git apply --check -R "$p" || { echo "not applied: $p" >&2; exit 1; }; done
./configure --prefix="$PREFIX" --enable-shared --disable-static --enable-pthreads --enable-gpl --enable-version3 \
  --enable-videotoolbox --enable-audiotoolbox --enable-libdav1d --enable-libx264 --enable-libx265 \
  --disable-xlib --disable-libxcb --disable-sdl2 --disable-vdpau --disable-doc --disable-debug --arch=arm64 \
  --extra-cflags="$FLOOR" --extra-ldflags="$FLOOR" > "$BASE/configure-macos-encode.log"
make -j"$NCPU" > "$BASE/make-macos-encode.log" 2>&1
rm -rf "$PREFIX"; make install > /dev/null
if otool -L "$PREFIX"/lib/*.dylib | grep -E '/opt/homebrew|/usr/local'; then echo "a Homebrew library is linked" >&2; exit 1; fi
for e in libx264 libx265; do "$PREFIX/bin/ffmpeg" -hide_banner -encoders 2>/dev/null | grep -q " $e " || { echo "$e is missing" >&2; exit 1; }; done
echo "installed n$FFMPEG_VERSION with x264 and x265 -> $PREFIX"
