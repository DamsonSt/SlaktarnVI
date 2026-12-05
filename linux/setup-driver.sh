#!/usr/bin/env bash
# Makes linux/driver: a COPY of Mesa's AMD Vulkan driver (RADV), built from
# Mesa's own source with this project's patches/mesa.patch. It is for this
# program only, through VK_DRIVER_FILES: the system's driver is neither
# replaced nor changed, nothing is installed and no rights are asked for.
# Delete linux/driver to undo it all.
#
#   ./setup-driver.sh            make it, or bring it up to the patch
#   ./setup-driver.sh --check    say what there is, change nothing
#
# Needs an AMD Radeon with resizable BAR, git, a C compiler and the tools it
# names, about 1.5 GB of disk and 5 to 15 minutes. Downloads Mesa's source from
# gitlab.freedesktop.org (and meson, mako, pyyaml from pypi.org into its own
# folder where the system has none).
# MESA_SOURCE=<a clone or URL> takes the source from there.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
TAG=mesa-26.3.1
COMMIT=fec8830e9c94b1d67f3d8469467d5529fb2978cd
SOURCE="${MESA_SOURCE:-https://gitlab.freedesktop.org/mesa/mesa.git}"
PATCH="$HERE/../patches/mesa.patch"
WORK="${SETUP_WORK:-${XDG_CACHE_HOME:-$HOME/.cache}/valhalla/driver-build}"
TARGET="${DRIVER_DIR:-$HERE/driver}"
CHECK=0; [[ "${1:-}" != --check ]] || CHECK=1
say() { printf '%s\n' "== $*"; }
fail() { printf 'VALHALLA: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -sm)" == "Linux x86_64" ]] || fail "the driver is for Linux on a 64-bit PC only"
(( EUID != 0 )) || fail "start this as yourself, not as root: nothing here needs it"
[[ -f "$PATCH" ]] || fail "missing: patches/mesa.patch"
[[ "$TARGET" == /* && "$TARGET" != / ]] || fail "DRIVER_DIR must be a full path: $TARGET"
STAMP="$COMMIT $(sha256sum < "$PATCH" | cut -c1-16)"

# The card: AMD, and all of its memory within the processor's reach. (Largest
# first: the graphics of the processor itself have a small piece of RAM.)
card="" most=0 seen=0
for dev in "${SYS_DRM:-/sys/class/drm}"/card*/device; do
    [[ "$(cat "$dev/vendor" 2>/dev/null || true)" == 0x1002 ]] || continue
    total="$(cat "$dev/mem_info_vram_total" 2>/dev/null || echo 0)"
    if (( total > most )); then
        card="$dev"; most=$total; seen="$(cat "$dev/mem_info_vis_vram_total" 2>/dev/null || echo 0)"
    fi
done
bar=ok
if [[ -z "$card" ]]; then
    bar="no AMD Radeon was found: this driver is for AMD cards only"
elif (( seen < most )); then
    bar="resizable BAR is off (the processor reaches $((seen >> 20)) of the card's $((most >> 20)) MB): turn on 'Above 4G Decoding' and 'Re-Size BAR' in the BIOS"
fi
[[ "$bar" == ok ]] && say "the card: $((most >> 20)) MB, all of it within reach (resizable BAR on)"

have=none
[[ ! -f "$TARGET/valhalla-driver" ]] || have="$(cat "$TARGET/valhalla-driver")"
if [[ "$have" == "$STAMP" && -f "$TARGET/lib/libvulkan_radeon.so" ]]; then
    [[ "$bar" == ok ]] || say "$bar"
    say "the driver is there and of this patch ($TAG): nothing to do"; exit 0
fi
if [[ "$have" == none ]]; then say "no driver yet"; else say "the driver is of another patch or Mesa"; fi
if (( CHECK )); then
    [[ "$bar" == ok ]] || say "$bar"
    say "to do: build $TAG with the patch"; exit 0
fi
[[ "$bar" == ok || "${ANY_CARD:-0}" == 1 ]] || fail "$bar (ANY_CARD=1 builds it all the same)"

missing=()
for tool in git ninja glslangValidator flex bison pkg-config python3; do command -v "$tool" >/dev/null || missing+=("$tool"); done
command -v gcc >/dev/null || command -v clang >/dev/null || missing+=(gcc)
command -v g++ >/dev/null || command -v clang++ >/dev/null || missing+=(g++)
if command -v pkg-config >/dev/null; then
    for lib in libdrm_amdgpu zlib libzstd libelf expat libudev wayland-client wayland-scanner x11 xcb xcb-randr xcb-keysyms \
               x11-xcb xcb-dri3 xcb-present xcb-shm xcb-sync xcb-xfixes xshmfence xrandr SPIRV-Tools; do
        pkg-config --exists "$lib" || missing+=("$lib")
    done
fi
if (( ${#missing[@]} )); then
    fail "missing: ${missing[*]}
  Arch/CachyOS: sudo pacman -S --needed base-devel git ninja glslang python libdrm zlib zstd libelf expat wayland libx11 libxcb xcb-util-keysyms libxshmfence libxrandr spirv-tools
  Fedora: sudo dnf install git gcc gcc-c++ ninja-build glslang flex bison python3 libdrm-devel zlib-devel libzstd-devel elfutils-libelf-devel expat-devel systemd-devel wayland-devel libX11-devel libxcb-devel xcb-util-keysyms-devel libxshmfence-devel libXrandr-devel spirv-tools-devel
  Debian/Ubuntu: sudo apt install git build-essential ninja-build glslang-tools flex bison pkg-config python3-venv libdrm-dev zlib1g-dev libzstd-dev libelf-dev libexpat1-dev libudev-dev libwayland-dev libx11-dev libx11-xcb-dev libxcb1-dev libxcb-randr0-dev libxcb-keysyms1-dev libxcb-dri3-dev libxcb-present-dev libxcb-shm0-dev libxcb-sync-dev libxcb-xfixes0-dev libxshmfence-dev libxrandr-dev spirv-tools-dev
  Bazzite: inside a distrobox (Fedora) with Fedora's line. Then start this again."
fi
mkdir -p "$WORK" "$(dirname "$TARGET")"
free_kb="$(df -Pk "$WORK" | awk 'NR==2{print $4}')"
(( free_kb > 2000000 )) || fail "about 2 GB of disk are needed here: $WORK"

# meson 1.5 or later with mako and yaml: the system's, else its own.
PY=python3
if ! python3 -c 'import mako, yaml, packaging' 2>/dev/null || ! command -v meson >/dev/null ||
   [[ "$(printf '%s\n' 1.5.0 "$(meson --version 2>/dev/null || echo 0)" | sort -V | head -1)" != 1.5.0 ]]; then
    PY="$WORK/venv/bin/python3"
    if ! "$PY" -c 'import mesonbuild, mako, yaml, packaging' 2>/dev/null; then
        say "meson, mako and pyyaml, into $WORK/venv"
        python3 -m venv "$WORK/venv" >"$WORK/venv.log" 2>&1 || fail "python could not make a folder for them (Debian: python3-venv): $WORK/venv.log"
        "$WORK/venv/bin/pip" install -q --disable-pip-version-check --only-binary=:all: \
            meson==1.12.1 mako==1.4.3 pyyaml==6.0.4 packaging==26.4 >>"$WORK/venv.log" 2>&1 || fail "they could not be had from pypi.org: $WORK/venv.log"
    fi
    export PATH="$WORK/venv/bin:$PATH"
fi

SRC="$WORK/$TAG"
if [[ "$(git -C "$SRC" rev-parse HEAD 2>/dev/null || true)" != "$COMMIT" || ! -f "$SRC/.git/valhalla-whole" ]]; then
    say "Mesa's source, $TAG (about 60 MB to download)"
    rm -rf -- "${SRC:?}"
    git init -q "$SRC"
    git -C "$SRC" fetch -q --depth 1 "$SOURCE" "refs/tags/$TAG" 2>"$WORK/fetch.log" ||
        fail "Mesa's source could not be had (network?): $WORK/fetch.log"
    got="$(git -C "$SRC" rev-parse 'FETCH_HEAD^{commit}')"
    [[ "$got" == "$COMMIT" ]] || fail "$TAG is not the one expected ($got instead of $COMMIT): nothing was built"
    git -C "$SRC" checkout -q --detach "$COMMIT"
    touch "$SRC/.git/valhalla-whole"
fi
git -C "$SRC" checkout -q -f "$COMMIT"
git -C "$SRC" clean -qfdx -e subprojects/packagecache
git -C "$SRC" apply --index "$PATCH" 2>"$WORK/apply.log" || fail "the patch does not fit $TAG: $WORK/apply.log"

say "building (5 to 15 minutes; the log: $WORK/build.log)"
BUILD="$WORK/build" STAGE="$WORK/stage"
rm -rf -- "${BUILD:?}" "${STAGE:?}"
{
    "$PY" -m mesonbuild.mesonmain setup "$BUILD" "$SRC" --prefix "$TARGET" --libdir lib --buildtype release -Db_ndebug=true \
        -Dvulkan-drivers=amd -Dgallium-drivers= -Dplatforms=x11,wayland -Dllvm=disabled \
        -Dgles1=disabled -Dgles2=disabled -Dopengl=false -Dgbm=disabled -Dglx=disabled -Degl=disabled \
        -Dvideo-codecs= -Dvulkan-layers= -Dtools= &&
    nice -n 10 ninja -C "$BUILD" -j "${JOBS:-$(nproc)}" &&
    DESTDIR="$STAGE" "$PY" -m mesonbuild.mesonmain install -C "$BUILD" --no-rebuild
} >"$WORK/build.log" 2>&1 </dev/null || fail "the build stopped: $(grep -iE 'error|not found' "$WORK/build.log" | tail -3 | tr '\n' ' ') (all of it: $WORK/build.log)"

NEW="$TARGET.new"
rm -rf -- "${NEW:?}"
mkdir -p "$NEW/lib" "$NEW/share/vulkan/icd.d"
cp -- "$STAGE$TARGET/lib/libvulkan_radeon.so" "$NEW/lib/"
[[ ! -d "$STAGE$TARGET/share/drirc.d" ]] || cp -r -- "$STAGE$TARGET/share/drirc.d" "$NEW/share/"
cp -- "$SRC/docs/license.rst" "$NEW/LICENSE-mesa.rst"
# (From its own folder: the copy may be moved with everything else.)
api="$(sed -nE 's/.*"api_version": *"([0-9.]+)".*/\1/p' "$STAGE$TARGET"/share/vulkan/icd.d/radeon_icd*.json | head -1)"
printf '{\n  "ICD": { "api_version": "%s", "library_arch": "64", "library_path": "../../../lib/libvulkan_radeon.so" },\n  "file_format_version": "1.0.1"\n}\n' \
    "${api:-1.4.0}" > "$NEW/share/vulkan/icd.d/radeon_icd.x86_64.json"

say "a try: does it load, and is it the patched one?"
if ! grep -qa RADV_VUM_AUDIT "$NEW/lib/libvulkan_radeon.so" ||
   ! python3 -I -c 'import ctypes,sys; ctypes.CDLL(sys.argv[1]).vk_icdGetInstanceProcAddr' "$NEW/lib/libvulkan_radeon.so" 2>"$WORK/try.log"; then
    rm -rf -- "${NEW:?}"; fail "the built driver does not load; the one before is kept: $WORK/try.log"
fi
if command -v vulkaninfo >/dev/null && ! VK_DRIVER_FILES="$NEW/share/vulkan/icd.d/radeon_icd.x86_64.json" timeout 60 vulkaninfo --summary 2>"$WORK/try.log" | tee -a "$WORK/try.log" | grep -i 'deviceName.*RADV' | sed 's/^/   /'; then
    rm -rf -- "${NEW:?}"; fail "the built driver finds no card; the one before is kept: $WORK/try.log"
fi
printf '%s\n' "$STAMP" > "$NEW/valhalla-driver"
if [[ -d "$TARGET" ]]; then
    OLD="$TARGET.before-$(date +%Y%m%d-%H%M%S)"
    mv -- "$TARGET" "$OLD"; say "the one before is kept: $OLD"
fi
mv -- "$NEW" "$TARGET"
rm -rf -- "${BUILD:?}" "${STAGE:?}"
say "done: $TARGET (the start script takes it by itself)"
