#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source_dir="$script_dir/../extension"
uuid="$(sed -n 's/.*"uuid": *"\([^"]*\)".*/\1/p' "$source_dir/metadata.json")"
target_dir="$HOME/.local/share/gnome-shell/extensions/$uuid"

mkdir -p "$target_dir"
rsync -a --delete "$source_dir/" "$target_dir/"
python3 - "$uuid" <<'PY'
import ast
import subprocess
import sys

uuid = sys.argv[1]
legacy_uuid = "gnome-direct-input-source-switch@ubuntu-26-setup.local"
value = subprocess.check_output(
    ['gsettings', 'get', 'org.gnome.shell', 'enabled-extensions'],
    text=True,
).strip()
extensions = ast.literal_eval(value)

modified = False
if legacy_uuid in extensions:
    extensions.remove(legacy_uuid)
    modified = True

if uuid not in extensions:
    extensions.append(uuid)
    modified = True

if modified:
    subprocess.check_call([
        'gsettings',
        'set',
        'org.gnome.shell',
        'enabled-extensions',
        str(extensions),
    ])
PY

echo "$uuid"
echo "Installed. Log out/in or reconnect the GNOME session if this is a new extension."
