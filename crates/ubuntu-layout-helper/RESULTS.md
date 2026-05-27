# Ubuntu Layout Helper Results

Date: 2026-04-30

## Scope

Implemented a minimal Ubuntu-side helper for layout state operations:

- `GET /health`
- `GET /layout`
- `POST /layout/en`
- `POST /layout/ru`
- `POST /layout/toggle`

Every endpoint except `/health` requires:

```text
Authorization: Bearer <token>
```

The token is read from:

```text
UBUNTU_LAYOUT_HELPER_TOKEN
```

## Backend

The helper calls the existing GNOME Shell extension over session D-Bus through
`gdbus call --session`.

This is intentionally an MVP backend. If latency matters after Windows daemon
integration, replace the subprocess calls with direct Rust D-Bus.

## Verification

Direct D-Bus smoke checks passed on Ubuntu:

```text
('us', uint32 0, 'en', 'English (US)')
([(uint32 0, 'us', 'en', 'English (US)'), (1, 'ru', 'ru', 'Russian')],)
```

Rust was installed user-locally through rustup without modifying shell profile
PATH. Build and unit tests passed:

```text
test result: ok. 4 passed; 0 failed
Finished `dev` profile [unoptimized + debuginfo]
```

Helper was started locally with a test token:

```bash
UBUNTU_LAYOUT_HELPER_TOKEN=<dev-token> ~/.cargo/bin/cargo run
```

HTTP checks passed:

```text
GET /health
{"ok":true,"service":"ubuntu-layout-helper","version":"0.1.0"}

GET /layout
{"ok":true,"layout":"en","source":{"index":0,"id":"us","shortName":"en","displayName":"English (US)"}}

POST /layout/en
{"ok":true,"layout":"en","message":"Activated 0:us:en:English (US)","source":{"index":0,"id":"us","shortName":"en","displayName":"English (US)"}}

POST /layout/ru
{"ok":true,"layout":"ru","message":"Activated 1:ru:ru:Russian","source":{"index":1,"id":"ru","shortName":"ru","displayName":"Russian"}}

POST /layout/toggle
{"ok":true,"layout":"en","message":"Activated 0:us:en:English (US)","source":{"index":0,"id":"us","shortName":"en","displayName":"English (US)"}}
```

Auth check passed for protected endpoints:

```text
HTTP/1.1 401 Unauthorized
{"ok":false,"error":"missing Authorization header"}
```
