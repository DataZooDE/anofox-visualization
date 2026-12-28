#!/usr/bin/env bash
# Download the DuckDB CLI ($DUCKDB_VERSION from .duckdb-version) for $PLATFORM
# into DIR (default $ROOT/.cache/duckdb-<version>-<platform>) and print the
# binary's path on stdout.
#   usage: scripts/release/install-duckdb-cli.sh [DIR]
set -euo pipefail
# shellcheck source=scripts/release/common.sh
. "$(dirname "$0")/common.sh"

DIR="${1:-$ROOT/.cache/duckdb-$DUCKDB_VERSION-$PLATFORM}"
BIN="$DIR/duckdb$EXE"
if [ -x "$BIN" ] && case "$("$BIN" --version 2>/dev/null)" in "$DUCKDB_VERSION "*) true ;; *) false ;; esac; then
  echo "$BIN"; exit 0
fi
mkdir -p "$DIR"
# 2.0 renamed the files, and has a .zip for Windows only
case "$DUCKDB_VERSION" in
  v1.*) FILE="duckdb_cli-${PLATFORM/_/-}.zip" ;;
  *) case "$PLATFORM" in windows_*) ext=zip ;; *) ext=tar.gz ;; esac
     FILE="duckdb-cli-${PLATFORM/_/-}.$ext" ;;
esac
URL="https://github.com/duckdb/duckdb/releases/download/$DUCKDB_VERSION/$FILE"
echo "downloading $URL" >&2
curl -fsSL --retry 3 -o "$DIR/$FILE" "$URL"
case "$FILE" in
  *.zip) "$PYTHON" -m zipfile -e "$DIR/$FILE" "$DIR" >&2 ;;
  *) tar -xzf "$DIR/$FILE" -C "$DIR" ;;
esac
rm -f "$DIR/$FILE"
chmod +x "$BIN"
"$BIN" --version >&2
echo "$BIN"
