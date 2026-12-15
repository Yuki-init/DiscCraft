#!/usr/bin/env bash
# M6.1140: the AppImage runtime, the ready-made program at the head of DiscCraft's AppImages that mounts the rest of the
# file. It is not DiscCraft's, and it contains libfuse, changed by the runtime's authors and under the LGPL-2.1. So
# NOTICE has the licence of every part of it, and each release carries its source beside the AppImages.
#
#   appimage-runtime.sh program <x86_64|aarch64> <file>   fetches the runtime into <file> and checks it
#   appimage-runtime.sh check <x86_64|aarch64> <file>     <file> is that runtime, and NOTICE and ATTRIBUTION.md are
#                                                         about it (package.sh asks before it makes an AppImage)
#   VERSION=0.1.0-alpha.29 appimage-runtime.sh source <folder>
#                                                         writes disccraft-$VERSION-appimage-runtime-source.tar.gz there
#
# What is below is the only place that says which runtime it is. For another one, change all of it: each command stops
# until the program, the sources and the notices belong together.
set -euo pipefail

runtime_version=20251108
runtime_commit=dd6cebedcbddde9c82f89b011e8e1d40b6e43868
runtime_sha256_x86_64=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
runtime_sha256_aarch64=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
# What the runtime's build scripts take from elsewhere: the Alpine Linux whose zstd, zlib, mimalloc and musl (the C
# library) it is linked with, and the libraries it is linked with besides musl.
alpine=3.21
linked="-lsquashfuse -lsquashfuse_ll -lzstd -lz -lfuse3 -lmimalloc"

# The sources, one a line: <name in NOTICE> <version> <licence file in it> <SHA-256> <file> <address> [<another address>]
sources="\
type2-runtime $runtime_version LICENSE f5fec23be76e50e2445ed2d018bac49b367490fc483c62c4637e99ec705d27ba type2-runtime-$runtime_commit.tar.gz https://github.com/AppImage/type2-runtime/archive/$runtime_commit.tar.gz
libfuse 3.15.0 LGPL2.txt 70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0 fuse-3.15.0.tar.xz https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz
squashfuse 0.5.2 LICENSE db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3 squashfuse-0.5.2.tar.gz https://github.com/vasi/squashfuse/archive/0.5.2.tar.gz
zstd 1.5.6 LICENSE 8c29e06cf42aacc1eafc4077ae2ec6c6fcb96a626157e0593d5e82a34fd403c1 zstd-1.5.6.tar.gz https://github.com/facebook/zstd/releases/download/v1.5.6/zstd-1.5.6.tar.gz
zlib 1.3.1 LICENSE 9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23 zlib-1.3.1.tar.gz https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz
mimalloc 2.1.7 LICENSE 0eed39319f139afde8515010ff59baf24de9e47ea316a315398e8027d198202d mimalloc-2.1.7.tar.gz https://github.com/microsoft/mimalloc/archive/v2.1.7.tar.gz
musl 1.2.5 COPYRIGHT a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4 musl-1.2.5.tar.gz https://distfiles.alpinelinux.org/distfiles/v$alpine/musl-1.2.5.tar.gz https://musl.libc.org/releases/musl-1.2.5.tar.gz"

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"

fail() {
  echo "error: the AppImage runtime (packaging/linux/appimage-runtime.sh): $*" >&2
  exit 1
}

# fetch <file> <SHA-256> <address>...: the first address that answers; what it gives has to have that SHA-256.
fetch() {
  local file="$1" sha256="$2" address
  shift 2
  for address; do
    if curl -fsSL --connect-timeout 20 --retry 2 --retry-all-errors -o "$file" "$address"; then
      echo "$sha256  $file" | sha256sum -c --quiet - >&2 \
        || fail "$address is not the file whose SHA-256 is written down ($sha256)"
      return
    fi
    echo "$address does not answer" >&2
  done
  fail "could not be fetched: $(basename "$file")"
}

program_sha256() {
  case "$1" in
    x86_64) echo "$runtime_sha256_x86_64" ;;
    aarch64) echo "$runtime_sha256_aarch64" ;;
    *) fail "there is none for $1" ;;
  esac
}

# NOTICE and ATTRIBUTION.md are about this runtime and these versions of its parts.
check_documents() {
  local name version _
  while read -r name version _; do
    grep -qF "$name $version" "$root/NOTICE" || fail "NOTICE does not name $name $version, which is in it"
    grep -qF "$name $version" "$root/ATTRIBUTION.md" || fail "ATTRIBUTION.md does not name $name $version, which is in it"
  done <<< "$sources"
}

check_program() {
  local arch="$1" file="$2" sha256 name version text _
  sha256="$(program_sha256 "$arch")"
  [ -s "$file" ] || fail "$file is not here"
  [ "$(sha256sum < "$file")" = "$sha256  -" ] \
    || fail "$file is not the one for $arch whose source and notices go out with it ($runtime_version, SHA-256 $sha256)"
  # What it says itself about its parts. (Of mimalloc and musl it says no version: those are $alpine's.)
  while read -r name version _; do
    case "$name" in
      type2-runtime) text="AppImage/type2-runtime/commit/${runtime_commit:0:7}" ;;
      squashfuse) text="squashfuse $version" ;;
      zlib) text="inflate $version Copyright" ;;
      libfuse | zstd) text="$version" ;;
      *) continue ;;
    esac
    tr '\0' '\n' < "$file" | grep -aF "$text" > /dev/null || fail "$file does not contain $name $version, but something else"
  done <<< "$sources"
  check_documents
}

write_source() {
  local out="$1" work name version licence sha256 file addresses base folder top notice text scripts
  base="disccraft-${VERSION:?}-appimage-runtime-source"
  mkdir -p "$out"
  out="$(cd "$out" && pwd)"
  check_documents
  work="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$work'" EXIT
  folder="$work/$base"
  mkdir "$folder"
  # (Compared without their spaces and line breaks.)
  words() { tr -s '[:space:]' ' ' | sed 's/^ //; s/ $//'; }
  notice="$(words < "$root/NOTICE")"
  while read -r name version licence sha256 file addresses; do
    # shellcheck disable=SC2086
    fetch "$folder/$file" "$sha256" $addresses
    top="$(tar -tf "$folder/$file" | sed -n '1s#/.*##p')"
    text="$(tar -xOf "$folder/$file" "$top/$licence" | words)"
    [ -n "$text" ] || fail "$file has no $licence"
    [[ "$notice" == *"$text"* ]] || fail "NOTICE does not have the licence of $name $version ($licence in $file) as it is there"
    echo "$name $version"
  done <<< "$sources"

  # The runtime is built from what is here and nothing else: its scripts fetch these very libfuse and squashfuse, and link
  # it with the libraries above.
  scripts="$work/scripts"
  mkdir "$scripts"
  tar -xf "$folder/type2-runtime-$runtime_commit.tar.gz" -C "$scripts" --strip-components=1
  [ "$(grep -cE '^ *(wget|curl|git clone) ' "$scripts/scripts/common/install-dependencies.sh")" = 2 ] \
    || fail "its build fetches something else than libfuse and squashfuse"
  for name in libfuse squashfuse; do
    sha256="$(awk -v name="$name" '$1 == name { print $4 }' <<< "$sources")"
    grep -qF "$sha256" "$scripts/scripts/common/install-dependencies.sh" || fail "it is built with another $name"
  done
  grep -qx "FROM alpine:$alpine" "$scripts/scripts/docker/Dockerfile" \
    || fail "it is built on another Alpine Linux than $alpine: look up its zstd, zlib, mimalloc and musl"
  grep -qE "^LIBS *= $linked\$" "$scripts/src/runtime/Makefile" || fail "it is linked with other libraries than $linked"
  [ -s "$scripts/patches/libfuse/mount.c.diff" ] || fail "its change to libfuse (mount.c.diff) is not in its source"

  cat > "$folder/README.txt" <<EOF
The source of the AppImage runtime in DiscCraft $VERSION

DiscCraft's AppImages start with a program that is not DiscCraft's: the AppImage runtime (type2-runtime
$runtime_version, https://github.com/AppImage/type2-runtime), which mounts the rest of the file and starts DiscCraft. It
is taken ready-made from that address and contains the libraries below. Nobody needs this file to run DiscCraft.

libfuse is one of them, changed by the runtime's authors (patches/libfuse/mount.c.diff in the runtime's source). It is
under the GNU Lesser General Public License, version 2.1 (LGPL2.txt in its archive). You may change it and build the
runtime again with your libfuse. The licences of all parts are in their archives, and in the file NOTICE of DiscCraft.

$(awk '{ printf "- %s %s: %s\n", $1, $2, $5 }' <<< "$sources")

To build the runtime (with Docker; scripts/chroot has a way without it):

  tar -xf type2-runtime-$runtime_commit.tar.gz
  cd type2-runtime-$runtime_commit
  ARCH=x86_64 scripts/docker/build-with-docker.sh

scripts/common/install-dependencies.sh fetches libfuse and squashfuse, applies the change to libfuse and builds both.
For a libfuse of your own, let it take yours instead. zstd, zlib, mimalloc and musl come as packages of Alpine Linux
$alpine; their sources are here as their authors released them. (Alpine's recipes, with its small changes to musl and to how
mimalloc is built: https://gitlab.alpinelinux.org/alpine/aports, branch $alpine-stable, main/musl, main/zstd, main/zlib,
community/mimalloc2.)

To put it in front of DiscCraft's AppImage, with appimagetool (https://github.com/AppImage/appimagetool):

  ./disccraft-$VERSION-x86_64.AppImage --appimage-extract
  appimagetool --no-appstream --runtime-file runtime-x86_64 squashfs-root
EOF
  (cd "$folder" && sha256sum -- * > "$work/sums" && mv "$work/sums" SHA256SUMS.txt)
  tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner -czf "$out/$base.tar.gz" "$base"
  ls -l "$out/$base.tar.gz"
}

case "${1:-}" in
  program)
    sha256="$(program_sha256 "${2:?}")"
    fetch "${3:?}" "$sha256" \
      "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-$2"
    check_program "$2" "$3"
    ;;
  check) check_program "${2:?}" "${3:?}" ;;
  source) write_source "${2:?}" ;;
  *) fail "program, check or source?" ;;
esac
