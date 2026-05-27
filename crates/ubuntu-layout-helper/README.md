# Ubuntu Layout Helper

Small Ubuntu-side HTTP helper for the Rusty Switcher two-component
architecture.

The Windows Rust daemon owns key detection and text transforms. This helper only
reads and changes the GNOME input source by calling the existing GNOME Shell
extension D-Bus API:

```text
local.ubuntu26setup.InputSourceSwitch
```

## API

Default bind address:

```text
127.0.0.1:8765
```

Set `UBUNTU_LAYOUT_HELPER_BIND` to listen on another address, for example
`0.0.0.0:8765` when the Windows daemon must connect over the local network.

Every endpoint except `/health` requires:

```text
Authorization: Bearer <token>
```

The token is read from `UBUNTU_LAYOUT_HELPER_TOKEN`. Do not commit real tokens.

Endpoints:

```text
GET  /health
GET  /layout
POST /layout/en
POST /layout/ru
POST /layout/toggle
```

Responses are JSON. Successful layout responses include:

```json
{
  "ok": true,
  "layout": "ru",
  "source": {
    "index": 1,
    "id": "ru",
    "shortName": "ru",
    "displayName": "Russian"
  }
}
```

## Build

```bash
scripts/ubuntu/build.sh
```

## Run

Local-only test:

```bash
export UBUNTU_LAYOUT_HELPER_TOKEN='<dev-token>'
scripts/ubuntu/run-helper.sh
```

Network-visible run for the Windows daemon:

```bash
export UBUNTU_LAYOUT_HELPER_TOKEN='replace-with-local-secret'
export UBUNTU_LAYOUT_HELPER_BIND='0.0.0.0:8765'
scripts/ubuntu/run-helper.sh
```

## Manual Checks

Direct extension smoke checks:

```bash
gdbus call --session \
  --dest local.ubuntu26setup.InputSourceSwitch \
  --object-path /local/ubuntu26setup/InputSourceSwitch \
  --method local.ubuntu26setup.InputSourceSwitch.Get

gdbus call --session \
  --dest local.ubuntu26setup.InputSourceSwitch \
  --object-path /local/ubuntu26setup/InputSourceSwitch \
  --method local.ubuntu26setup.InputSourceSwitch.List
```

Helper checks:

```bash
export UBUNTU_LAYOUT_HELPER_TOKEN='<dev-token>'
scripts/ubuntu/check-helper.sh
```

Equivalent manual `curl` commands:

```bash
curl -s http://127.0.0.1:8765/health

curl -s \
  -H 'Authorization: Bearer <dev-token>' \
  http://127.0.0.1:8765/layout

curl -s -X POST \
  -H 'Authorization: Bearer <dev-token>' \
  http://127.0.0.1:8765/layout/en

curl -s -X POST \
  -H 'Authorization: Bearer <dev-token>' \
  http://127.0.0.1:8765/layout/ru

curl -s -X POST \
  -H 'Authorization: Bearer <dev-token>' \
  http://127.0.0.1:8765/layout/toggle
```

## Notes

The MVP shells out to `gdbus call --session ...` for debuggability. If this hop
is measurable in daily use, replace it with direct Rust D-Bus using `zbus` or an
equivalent crate.
