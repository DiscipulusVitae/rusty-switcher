# GNOME Direct Input Source Switch

This extension integrates with `ubuntu-layout-helper` to switch layout sources directly in the GNOME session.

The extension exposes a tiny session D-Bus API:

```bash
gdbus call --session \
  --dest local.ubuntu26setup.InputSourceSwitch \
  --object-path /local/ubuntu26setup/InputSourceSwitch \
  --method local.ubuntu26setup.InputSourceSwitch.Toggle
```

It calls GNOME Shell's input source API directly with `interactive=false`, so it
avoids the visible `Super+Space` switcher popup.

The preferred and only supported path is:

```text
Windows Rust daemon -> Ubuntu helper HTTP API -> GNOME extension D-Bus API
```

`Pause/Break` is intentionally kept free for the future correction workflow.

Install locally:

```bash
crates/ubuntu-layout-helper/gnome-direct-switch/bin/install-local-extension.sh
```

Logs:

```text
~/.local/state/rusty-switcher/gnome-direct-switch.log
```

GNOME Shell caches extension modules. After changing `extension.js`, log out/in
or reconnect the GNOME/RDP session before testing the new implementation.
