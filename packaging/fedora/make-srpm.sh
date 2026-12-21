#!/bin/sh
# Build a source RPM of tuxedo-rs from a git commit.
#
# Usage: packaging/fedora/make-srpm.sh [git-ref] [output-dir]
#
# The Rust crates are downloaded with `cargo vendor` and put into a second
# tarball, so the RPM itself builds without network access (like on COPR).
set -eu

ref=${1:-HEAD}
outdir=$(realpath -m "${2:-.}")
cd "$(git rev-parse --show-toplevel)"

commit=$(git rev-parse --verify "$ref^{commit}")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' tailord/Cargo.toml | head -n 1)
# The commit time (UTC) is part of the release, so newer commits always
# get a higher version, even several on the same day.
date=$(TZ=UTC git log -1 --format=%cd --date=format-local:%Y%m%d%H%M%S "$commit")
changelog_date=$(LC_ALL=C git log -1 --format=%cd --date=format:'%a %b %d %Y' "$commit")
name=tuxedo-rs-$version
spec_in=$(pwd)/packaging/fedora/tuxedo-rs.spec.in

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$outdir"

git archive --format=tar.gz --prefix="$name/" -o "$outdir/$name.tar.gz" "$commit"
tar -xzf "$outdir/$name.tar.gz" -C "$work"

# The GUI has its own Cargo.lock, so vendor the crates of both.
cd "$work/$name"
cargo vendor --locked --versioned-dirs --sync tailor_gui/Cargo.toml vendor \
    > cargo-vendor-config.toml
tar -cf - vendor cargo-vendor-config.toml | xz -T0 > "$outdir/$name-vendor.tar.xz"

sed -e "s|@COMMIT@|$commit|" \
    -e "s|@DATE@|$date|" \
    -e "s|@VERSION@|$version|g" \
    -e "s|@CHANGELOG_DATE@|$changelog_date|" \
    "$spec_in" > "$outdir/tuxedo-rs.spec"

rpmbuild -bs \
    --define "_sourcedir $outdir" \
    --define "_srcrpmdir $outdir" \
    "$outdir/tuxedo-rs.spec"
