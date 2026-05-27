#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

has_config=false
for arg in "$@"; do
  if [[ "$arg" == "--config" ]]; then
    has_config=true
    break
  fi
done

if [[ "$has_config" == "false" && -z "${UBUNTU_LAYOUT_HELPER_TOKEN:-}" ]]; then
  echo "UBUNTU_LAYOUT_HELPER_TOKEN or --config parameter is required" >&2
  exit 2
fi

cargo_bin="${CARGO:-cargo}"
if ! command -v "$cargo_bin" >/dev/null 2>&1 && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
  cargo_bin="$HOME/.cargo/bin/cargo"
fi

exec "$cargo_bin" run -p ubuntu-layout-helper -- "$@"
