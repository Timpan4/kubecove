#!/usr/bin/env bash
# Fails if any of the ELF files needs a newer glibc than the given version.
# Usage: check-glibc-floor.sh <version> <file>...
set -euo pipefail
floor="${1:?glibc version required}"
shift
(( $# > 0 )) || { echo "No files to check" >&2; exit 1; }
failed=0
for file in "$@"; do
  versions="$(readelf --version-info --wide "$file")"
  # The loader skips missing versions marked WEAK, such as the pidfd calls that std probes for.
  newest="$(sed -nE '/Flags: WEAK/d; s/.*Name: GLIBC_([0-9.]+) .*/\1/p' <<< "$versions" | sort -Vu | tail -n 1)"
  echo "$(basename "$file") needs glibc ${newest:-(none)}"
  if [[ "$(printf '%s\n' "$floor" "${newest:-0}" | sort -V | tail -n 1)" != "$floor" ]]; then
    echo "$file needs glibc $newest, newer than $floor" >&2
    failed=1
  fi
done
exit "$failed"
