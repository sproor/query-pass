#!/usr/bin/env bash
# Builds the package and checks what is in it. Prints the path of the package.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() {
    echo "package: $1" >&2
    exit 1
}

version=$(cargo metadata --format-version 1 --no-deps --locked |
    jq -r '.packages[] | select(.name == "query-pass") | .version')
deb=target/release/bundle/deb/query-pass_${version}_amd64.deb
rm -f "$deb"

[[ -d ui/node_modules ]] || npm --prefix ui ci
mkdir -p target
scripts/third-party-licenses.py target/THIRD-PARTY-LICENSES
# Without this the programs hold the paths of the computer that built them.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build --remap-path-prefix=$PWD=/build/query-pass"
cargo build --release --locked -p query-pass-mcp
# Builds the frontend as well.
npm --prefix ui run tauri -- build --bundles deb -- --locked

[[ -f $deb ]] || fail "$deb was not built"
unpacked=$(mktemp -d)
trap 'rm -rf "$unpacked"' EXIT

# The bundler of Tauri always adds a library for sound and video behind `asset://`. The app has no
# such addresses and never loads it, so the package goes without it.
dpkg-deb --raw-extract "$deb" "$unpacked/with"
rm -r "$unpacked/with/usr/lib/query-pass/gstreamer-1.0"
rmdir "$unpacked/with/usr/lib/query-pass" "$unpacked/with/usr/lib"
sed -i '\#usr/lib/query-pass/gstreamer-1.0/#d' "$unpacked/with/DEBIAN/md5sums"
dpkg-deb --root-owner-group -Zxz --build "$unpacked/with" "$deb" >&2
rm -r "$unpacked/with"

dpkg-deb --extract "$deb" "$unpacked"
(cd "$unpacked" && dpkg-deb --ctrl-tarfile "$OLDPWD/$deb" | tar --extract --to-stdout ./md5sums |
    md5sum --check --quiet) || fail "a sum in the package is wrong"
expected="usr/bin/query-pass
usr/bin/query-pass-mcp
usr/share/applications/query-pass.desktop
usr/share/doc/query-pass/THIRD-PARTY-LICENSES
usr/share/doc/query-pass/copyright
usr/share/icons/hicolor/128x128/apps/query-pass.png
usr/share/icons/hicolor/256x256@2/apps/query-pass.png
usr/share/icons/hicolor/32x32/apps/query-pass.png
usr/share/icons/hicolor/512x512/apps/query-pass.png"
found=$(cd "$unpacked" && find . -type f -printf '%P\n' | LC_ALL=C sort)
[[ $found == "$expected" ]] || fail "unexpected files:
$(diff <(echo "$expected") <(echo "$found"))"

licences=$unpacked/usr/share/doc/query-pass/THIRD-PARTY-LICENSES
# One of each kind: a crate, a copied text, a package of the frontend, the library of Rust itself.
for name in mysql_async dlopen2 vue/reactivity "Rust standard library"; do
    grep --quiet "^- .*$name" "$licences" || fail "the licences do not name $name"
done
if grep --quiet --fixed-strings "$HOME" "$licences"; then
    fail "the licences hold a path of this computer"
fi

for program in query-pass query-pass-mcp; do
    file=$unpacked/usr/bin/$program
    [[ $(stat --format=%a "$file") == 755 ]] || fail "$program has the wrong mode"
    [[ $("$file" --version) == "$program $version" ]] || fail "$program --version is wrong"
    if grep --quiet --fixed-strings --text "$HOME" "$file"; then
        fail "$program holds a path of this computer"
    fi
done

# Libraries that a program loads while it runs are in no list of the linker, so they are named here.
depends=$(dpkg-deb --field "$deb" Depends)
for package in libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 openssh-client; do
    [[ $depends == *"$package"* ]] || fail "$package is not in the dependencies: $depends"
done

echo "$deb"
