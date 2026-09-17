#!/usr/bin/env python3
"""
Слушатель событий AT-SPI и хелпер извлечения контекста текста для rusty-voice-input (focused_text).

Safety constraints:
- Первичное получение источника только через live event listener (`event.source`).
- Никакого глобального обхода дерева доступности (zero tree crawl / scan).
- Proven unbound Atspi.Text доступ без GI method-shadowing trap.
- Кэш событий хранит только структурную идентичность и эпоху фокуса; чтение текста
  выполняется свежим строго при получении команды READ_CONTEXT.
- Вызовы AT-SPI выполняются в контексте потока GLib MainLoop через GLib.idle_add.
- Ограниченные объёмы чтения (bounded reads: до 256 символов до каретки, до 128 после).
- Полезная нагрузка никогда не логируется в stdout/stderr.
"""

import argparse
import json
import os
import signal
import socket
import sys
import threading
import time

try:
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib
except Exception as exc:
    print(f"[ERROR] AT-SPI GI module unavailable: {exc}", file=sys.stderr, flush=True)
    sys.exit(1)

DEFAULT_SOCKET_PATH = "/tmp/rusty_focused_text_atspi.sock"
MAX_BEFORE_CARET_CHARS = 256
MAX_AFTER_CARET_CHARS = 128


class ListenerState:
    def __init__(self):
        self.lock = threading.Lock()
        self.active_source = None
        self.active_pid = None
        self.active_role = None
        self.active_name = ""
        self.active_path = None
        self.is_focused = False
        self.has_text_iface = False
        self.focus_epoch = 0
        self.observed_at_ms = 0
        self.loop = None
        self.running = True
        self.ready = False


state = ListenerState()


def on_atspi_event(event):
    source = event.source
    if source is None:
        return

    now_ms = int(time.time() * 1000)
    event_type = event.type

    with state.lock:
        try:
            pid = int(source.get_process_id())
            role = int(source.get_role())
            name = source.get_name() or ""
            path = None
            if hasattr(source, "get_object_path"):
                try:
                    path = source.get_object_path()
                except Exception:
                    path = None

            # Проверяем интерфейс текста через безопасный вызов get_text()
            ti = None
            try:
                ti = source.get_text()
            except Exception:
                ti = None
            has_text = ti is not None

            if event_type == "object:state-changed:focused":
                # detail1: 1 при получении фокуса, 0 при потере
                focused = bool(event.detail1)
                state.is_focused = focused
                state.focus_epoch += 1
                state.active_source = source
                state.active_pid = pid
                state.active_role = role
                state.active_name = name
                state.active_path = path
                state.has_text_iface = has_text
                state.observed_at_ms = now_ms

            elif event_type in ("object:text-caret-moved", "object:text-selection-changed", "object:text-changed"):
                state.active_source = source
                state.active_pid = pid
                state.active_role = role
                state.active_name = name
                state.active_path = path
                state.is_focused = True
                state.has_text_iface = has_text
                state.observed_at_ms = now_ms

        except Exception:
            # Ошибки в обработчике не должны прерывать цикл событий
            pass


def handle_client_connection(client_sock):
    try:
        buf = b""
        while state.running:
            chunk = client_sock.recv(4096)
            if not chunk:
                break
            buf += chunk
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                line = line.strip()
                if not line:
                    continue
                try:
                    req = json.loads(line.decode("utf-8"))
                    resp = process_request(req)
                except Exception as exc:
                    resp = {"status": "ERROR", "message": str(exc)}
                data = json.dumps(resp).encode("utf-8") + b"\n"
                client_sock.sendall(data)
                if req.get("cmd") == "SHUTDOWN":
                    return
    finally:
        client_sock.close()


def _do_read_context_in_glib(max_before, max_after):
    with state.lock:
        source = state.active_source
        if source is None:
            return {"status": "UNAVAILABLE", "reason": "NoActiveSource"}

        # Pre-read focus check
        try:
            state_set = source.get_state_set()
            if not state_set.contains(Atspi.StateType.FOCUSED):
                state.is_focused = False
                return {"status": "UNAVAILABLE", "reason": "SourceNotFocused"}
        except Exception:
            return {"status": "UNAVAILABLE", "reason": "SourceNotFocused"}

        # Proven unbound Atspi.Text interface access
        try:
            ti = source.get_text()
        except Exception as exc:
            return {"status": "UNAVAILABLE", "reason": f"TextInterfaceMissing: {exc}"}

        if ti is None:
            return {"status": "UNAVAILABLE", "reason": "TextInterfaceMissing"}

        try:
            caret = int(Atspi.Text.get_caret_offset(ti))
            total = int(Atspi.Text.get_character_count(ti))

            start_before = max(0, caret - max_before)
            text_before = Atspi.Text.get_text(ti, start_before, caret) if caret > start_before else ""

            end_after = min(total, caret + max_after)
            text_after = Atspi.Text.get_text(ti, caret, end_after) if end_after > caret else ""

            n_sel = int(Atspi.Text.get_n_selections(ti))
            sel_start = None
            sel_end = None
            if n_sel > 0:
                try:
                    r = Atspi.Text.get_selection(ti, 0)
                    if r.start_offset != r.end_offset:
                        sel_start = int(r.start_offset)
                        sel_end = int(r.end_offset)
                except Exception:
                    sel_start = None
                    sel_end = None

            # Post-read focus verification
            state_set = source.get_state_set()
            if not state_set.contains(Atspi.StateType.FOCUSED):
                state.is_focused = False
                return {"status": "UNAVAILABLE", "reason": "SourceNotFocused"}

            return {
                "status": "OK",
                "text_before": text_before,
                "text_after": text_after,
                "caret_offset": caret,
                "selection_start": sel_start,
                "selection_end": sel_end,
                "total_chars": total,
                "epoch": state.focus_epoch,
            }

        except Exception as exc:
            return {"status": "UNAVAILABLE", "reason": f"ReadFailed: {exc}"}


def _do_validate_focus_in_glib():
    with state.lock:
        if state.active_source is None:
            return {"status": "OK", "is_focused": False, "epoch": state.focus_epoch}
        try:
            state_set = state.active_source.get_state_set()
            focused = state_set.contains(Atspi.StateType.FOCUSED)
            state.is_focused = focused
            return {"status": "OK", "is_focused": focused, "epoch": state.focus_epoch}
        except Exception:
            return {"status": "OK", "is_focused": False, "epoch": state.focus_epoch}


def process_request(req):
    cmd = req.get("cmd", "")

    if cmd == "PING":
        if not state.ready:
            return {"status": "UNAVAILABLE", "reason": "HelperNotReady"}
        return {"status": "OK", "ready": True}

    elif cmd == "GET_STATE":
        with state.lock:
            if state.active_source is None:
                return {"status": "OK", "state": None, "epoch": state.focus_epoch}
            return {
                "status": "OK",
                "epoch": state.focus_epoch,
                "state": {
                    "identity": {
                        "pid": state.active_pid,
                        "role": state.active_role,
                        "name": state.active_name,
                        "object_path": state.active_path,
                    },
                    "process_identity": {
                        "pid": state.active_pid,
                        "uid": os.getuid() if hasattr(os, "getuid") else None,
                    },
                    "is_focused": state.is_focused,
                    "has_text_iface": state.has_text_iface,
                    "focus_epoch": state.focus_epoch,
                }
            }

    elif cmd == "VALIDATE_FOCUS":
        evt = threading.Event()
        res_holder = [None]

        def _action():
            try:
                res_holder[0] = _do_validate_focus_in_glib()
            except Exception as e:
                res_holder[0] = {"status": "ERROR", "message": str(e)}
            finally:
                evt.set()
            return False

        GLib.idle_add(_action)
        if not evt.wait(timeout=2.0):
            return {"status": "UNAVAILABLE", "reason": "ValidateFocusTimeout"}
        return res_holder[0]

    elif cmd == "READ_CONTEXT":
        max_before = min(int(req.get("max_before", 256)), MAX_BEFORE_CARET_CHARS)
        max_after = min(int(req.get("max_after", 128)), MAX_AFTER_CARET_CHARS)

        evt = threading.Event()
        res_holder = [None]

        def _action():
            try:
                res_holder[0] = _do_read_context_in_glib(max_before, max_after)
            except Exception as e:
                res_holder[0] = {"status": "ERROR", "message": str(e)}
            finally:
                evt.set()
            return False

        GLib.idle_add(_action)
        if not evt.wait(timeout=2.0):
            return {"status": "UNAVAILABLE", "reason": "ReadTimeout"}
        return res_holder[0]

    elif cmd == "SHUTDOWN":
        state.running = False
        if state.loop is not None and state.loop.is_running():
            state.loop.quit()
        return {"status": "OK"}

    else:
        return {"status": "ERROR", "message": f"Unknown command: {cmd}"}


def run_socket_server(sock_path):
    if os.path.exists(sock_path):
        try:
            os.remove(sock_path)
        except OSError:
            pass

    server_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server_sock.bind(sock_path)
    server_sock.listen(5)
    server_sock.settimeout(0.5)

    try:
        while state.running:
            try:
                conn, _ = server_sock.accept()
                client_thread = threading.Thread(
                    target=handle_client_connection, args=(conn,), daemon=True
                )
                client_thread.start()
            except socket.timeout:
                continue
            except OSError:
                break
    finally:
        server_sock.close()
        if os.path.exists(sock_path):
            try:
                os.remove(sock_path)
            except OSError:
                pass


def main():
    parser = argparse.ArgumentParser(description="AT-SPI live focused text helper")
    parser.add_argument("--socket", default=DEFAULT_SOCKET_PATH, help="Path to Unix domain socket")
    args = parser.parse_args()

    sock_path = args.socket

    # 1. Initialize AT-SPI
    if Atspi.init() != 0:
        print("[ERROR] Atspi.init() failed", file=sys.stderr, flush=True)
        sys.exit(1)

    # 2. Register event listener
    listener = Atspi.EventListener.new(on_atspi_event)
    events = [
        "object:state-changed:focused",
        "object:text-caret-moved",
        "object:text-selection-changed",
        "object:text-changed",
    ]
    for ev in events:
        if not listener.register(ev):
            print("[WARN] Failed to register AT-SPI event", file=sys.stderr, flush=True)

    # 3. Start socket server in worker thread
    server_thread = threading.Thread(target=run_socket_server, args=(sock_path,), daemon=True)
    server_thread.start()

    # 4. Run GLib MainLoop
    loop = GLib.MainLoop()
    state.loop = loop
    state.ready = True

    def on_sig(signum, _frame):
        state.running = False
        if loop.is_running():
            loop.quit()

    signal.signal(signal.SIGINT, on_sig)
    signal.signal(signal.SIGTERM, on_sig)

    try:
        loop.run()
    finally:
        state.running = False
        if os.path.exists(sock_path):
            try:
                os.remove(sock_path)
            except OSError:
                pass


if __name__ == "__main__":
    main()
