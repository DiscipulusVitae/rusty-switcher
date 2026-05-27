#!/usr/bin/env bash
set -euo pipefail

bus_name='local.ubuntu26setup.InputSourceSwitch'
object_path='/local/ubuntu26setup/InputSourceSwitch'
method='local.ubuntu26setup.InputSourceSwitch.Toggle'
log_dir="${XDG_STATE_HOME:-$HOME/.local/state}/rusty-switcher"
log_file="$log_dir/gnome-direct-switch.log"

mkdir -p "$log_dir"

timestamp() {
  date '+%Y%m%d%H%M%S'
}

log() {
  printf '%s | %s\n' "$(timestamp)" "$*" >> "$log_file"
}

if output=$(gdbus call --session \
  --dest "$bus_name" \
  --object-path "$object_path" \
  --method "$method" 2>&1); then
  log "Toggle ok: $output"
else
  status=$?
  log "Toggle failed($status): $output"
  exit "$status"
fi
