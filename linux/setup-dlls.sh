#!/usr/bin/env bash
# Fetches the Windows DLLs the program needs and this repository does not hold, from their makers'
# own releases, each checked against its SHA-256 before it is kept (the pins of VIctory-xmem's
# setup.sh):
#   keep/ms-d3d/d3dcompiler_47.dll  Microsoft's shader compiler, a Windows 10 SDK build (mozilla/fxc2)
#   keep/ms-d3d/dxil.dll            Microsoft's DXIL signer (DirectX Shader Compiler v1.9.2609)
#   keep/fidelityfx/                AMD FSR and frame generation (FidelityFX SDK 2.4), unless --no-fsr
# A DLL already there is kept (one you put there yourself too), unless it is damaged, the old
# 6.3.9600 shader compiler, or --force is given. Nothing is installed anywhere else and no rights
# are asked for; delete the files to undo it.
#
#   ./setup-dlls.sh            fetch what is missing
#   ./setup-dlls.sh --check    say what there is, change nothing
#   ./setup-dlls.sh --no-fsr   Microsoft's two only
#   ./setup-dlls.sh --force    fetch all of them again
#
# Needs curl, sha256sum and unzip. Downloads about 125 MB (36 MB with --no-fsr) from github.com and
# raw.githubusercontent.com.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
MS="$HERE/keep/ms-d3d"
FX="$HERE/keep/fidelityfx"
WORK="${SETUP_WORK:-${XDG_CACHE_HOME:-$HOME/.cache}/valhalla/dlls}"
CHECK=0 FSR=1 FORCE=0
for a in "$@"; do
    case "$a" in
        --check) CHECK=1 ;;
        --no-fsr) FSR=0 ;;
        --force) FORCE=1 ;;
        *) printf 'VALHALLA: %s\n' "unknown option $a (--check, --no-fsr, --force)" >&2; exit 2 ;;
    esac
done
say() { printf '%s\n' "== $*"; }
fail() { printf 'VALHALLA: %s\n' "$*" >&2; exit 1; }
(( EUID != 0 )) || fail "start this as yourself, not as root: nothing here needs it"

D3DCOMPILER_URL=https://raw.githubusercontent.com/mozilla/fxc2/9aba9b11079303d5577e0e3eb455f4d00f3b5946/dll/d3dcompiler_47.dll
D3DCOMPILER_SUM=4432bbd1a390874f3f0a503d45cc48d346abc3a8c0213c289f4b615bf0ee84f3
DXC_URL=https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.9.2609/dxc_2026_09_29.zip
DXC_SUM=ad31b1fc8443175d204f77a611fdb3ef2ec42759bdc2f1167368de24a4a7e7f1
FSR_BASE=https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin
FSR_UP_SUM=aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace
FSR_FG_SUM=e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6

# What is wrong with the DLL at $1 (empty: nothing): not there, not a 64-bit Windows DLL, or
# (for the shader compiler) the old 6.3.9600 one, which knows no shader model 5.1.
fault() {
    local f=$1
    [[ -s "$f" ]] || { echo "missing"; return; }
    [[ "$(head -c 2 "$f")" == MZ ]] || { echo "not a DLL (a web page?)"; return; }
    local pe machine
    pe=$(od -An -t u4 -j 60 -N 4 "$f" | tr -d ' ')
    machine=$(od -An -t x2 -j $((pe + 4)) -N 2 "$f" | tr -d ' ')
    [[ "$machine" == 8664 ]] || { echo "not for 64-bit x86 (machine $machine)"; return; }
    if [[ "$(basename "$f")" == d3dcompiler_47.dll ]] && LC_ALL=C grep -qaP '6\x00\.\x003\x00\.\x009\x006\x000\x000' "$f"; then
        echo "the old 6.3.9600 build (the world would be black)"
        return
    fi
}

# Downloads $1 to $3 if its SHA-256 is $2; fails otherwise (nothing is kept then).
fetch() {
    local url=$1 sum=$2 to=$3 part
    part="$WORK/$(basename "$to").part"
    mkdir -p "$WORK" "$(dirname "$to")"
    say "fetching $(basename "$to") from ${url#https://}"
    curl -fL --retry 3 --connect-timeout 20 -o "$part" "$url" || { rm -f "$part"; fail "could not download $url"; }
    echo "$sum  $part" | sha256sum -c --status || { rm -f "$part"; fail "$(basename "$to"): its SHA-256 is not the one expected: not kept"; }
    mv -f "$part" "$to"
}

# Whether the DLL at $1 is to be fetched: missing, faulty or --force (and says what it found).
wanted() {
    local f=$1 why
    why=$(fault "$f")
    if [[ -z "$why" ]]; then
        if (( FORCE )); then say "$(basename "$f"): there; fetched again (--force)"; return 0; fi
        say "$(basename "$f"): there, kept ($f)"
        return 1
    fi
    say "$(basename "$f"): $why"
    return 0
}

need=()
for tool in curl sha256sum unzip od; do command -v "$tool" >/dev/null || need+=("$tool"); done
todo=0
wanted "$MS/d3dcompiler_47.dll" && todo=1 && do_d3d=1 || do_d3d=0
wanted "$MS/dxil.dll" && todo=1 && do_dxil=1 || do_dxil=0
do_up=0 do_fg=0
if (( FSR )); then
    wanted "$FX/amd_fidelityfx_upscaler_dx12.dll" && todo=1 && do_up=1 || true
    wanted "$FX/amd_fidelityfx_framegeneration_dx12.dll" && todo=1 && do_fg=1 || true
fi
if (( CHECK )); then
    (( todo )) && say "to fetch: run ./setup-dlls.sh" || say "all there"
    exit 0
fi
(( todo )) || { say "all there"; exit 0; }
(( ${#need[@]} == 0 )) || fail "install first: ${need[*]}"

if (( do_d3d )); then fetch "$D3DCOMPILER_URL" "$D3DCOMPILER_SUM" "$MS/d3dcompiler_47.dll"; fi
if (( do_dxil )); then
    fetch "$DXC_URL" "$DXC_SUM" "$WORK/dxc.zip"
    rm -rf "$WORK/dxc"
    # The zip is made on Windows: its names may use backslashes (bin\x64\dxil.dll), so '?' matches
    # either separator, and unzip's exit code 1 (only a warning about those backslashes) is not a failure.
    rc=0; unzip -q -o -j "$WORK/dxc.zip" 'bin?x64?dxil.dll' -d "$WORK/dxc" || rc=$?
    (( rc <= 1 )) && [[ -s "$WORK/dxc/dxil.dll" ]] || fail "no bin/x64/dxil.dll in the DirectX Shader Compiler's zip (unzip code $rc)"
    mv -f "$WORK/dxc/dxil.dll" "$MS/dxil.dll"
    rm -rf "$WORK/dxc" "$WORK/dxc.zip"
fi
if (( do_up )); then fetch "$FSR_BASE/amd_fidelityfx_upscaler_dx12.dll" "$FSR_UP_SUM" "$FX/amd_fidelityfx_upscaler_dx12.dll"; fi
if (( do_fg )); then fetch "$FSR_BASE/amd_fidelityfx_framegeneration_dx12.dll" "$FSR_FG_SUM" "$FX/amd_fidelityfx_framegeneration_dx12.dll"; fi

# What was kept is what the program will find.
bad=0
for f in "$MS/d3dcompiler_47.dll" "$MS/dxil.dll"; do
    why=$(fault "$f")
    [[ -z "$why" ]] || { say "$(basename "$f"): $why"; bad=1; }
done
(( bad == 0 )) || fail "the shader compiler is not ready"
say "done: $MS$( (( FSR )) && printf ' and %s' "$FX" )"
