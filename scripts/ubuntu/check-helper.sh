#!/usr/bin/env bash
set -euo pipefail

base_url="${UBUNTU_LAYOUT_HELPER_URL:-http://127.0.0.1:8765}"
token="${UBUNTU_LAYOUT_HELPER_TOKEN:-}"

if [[ -z "$token" ]]; then
  echo "UBUNTU_LAYOUT_HELPER_TOKEN is required" >&2
  exit 2
fi

curl -sS "$base_url/health"
printf '\n'
curl -sS -H "Authorization: Bearer $token" "$base_url/layout"
printf '\n'
curl -sS -X POST -H "Authorization: Bearer $token" "$base_url/layout/en"
printf '\n'
curl -sS -X POST -H "Authorization: Bearer $token" "$base_url/layout/ru"
printf '\n'
curl -sS -X POST -H "Authorization: Bearer $token" "$base_url/layout/toggle"
printf '\n'
