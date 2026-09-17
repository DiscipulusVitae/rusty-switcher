#!/usr/bin/env python3
"""
Production IBus disposable engine helper for rusty-voice-input (ibus_helper).
Meets safety contract:
- process_key_event() returns False and does not intercept normal physical typing.
- No preedit UI or candidate UI.
- Local command COMMIT_UTF8(text) and COMMIT_WITH_EXPECTED_STATE(path, text) call
  ibus_engine_commit_text() via engine.commit_text(IBus.Text.new_from_string(text)).
- Tracks focus_in, focus_out, enable, disable.
- Structural focus/epoch guard: fail-closed if focus is lost or target state changed.
- Restores previous global engine on quit / restore command.
- Exposes status and commands via local Unix domain socket.
"""

import argparse
import hashlib
import json
import os
import signal
import socket
import struct
import sys
import threading
import time

try:
    import gi
    gi.require_version('IBus', '1.0')
    from gi.repository import IBus, GLib
except Exception as e:
    print(f"[ERROR] IBus GObject introspection not available: {e}", file=sys.stderr, flush=True)
    sys.exit(1)

DEFAULT_SOCKET_PATH = "/tmp/rusty_voice_ibus.sock"
DEFAULT_ENGINE_NAME = "rusty-voice-delivery"
DEFAULT_COMPONENT_NAME = "org.freedesktop.IBus.RustyVoiceInput"
DEFAULT_RESTORE_ENGINE = "xkb:us::eng"


class EngineState:
    def __init__(self):
        self.lock = threading.Lock()
        self.active_engine = None
        self.enabled = False
        self.has_focus = False
        self.focus_in_count = 0
        self.focus_out_count = 0
        self.epoch = 0
        self.key_events_passed = 0
        self.client_object_path = None
        self.engines_by_path = {}
        self.last_committed_chars = 0
        self.invocation_ordinal = 0


state = EngineState()


class DisposableVoiceEngine(IBus.Engine):
    __gtype_name__ = 'DisposableVoiceEngine'

    def do_enable(self):
        with state.lock:
            state.enabled = True
            state.active_engine = self
            state.client_object_path = self.get_object_path()
            state.engines_by_path[state.client_object_path] = self
            state.epoch += 1

    def do_disable(self):
        with state.lock:
            state.enabled = False
            if state.active_engine == self:
                state.active_engine = None
                state.has_focus = False
            state.epoch += 1

    def do_focus_in(self):
        with state.lock:
            state.has_focus = True
            state.active_engine = self
            state.focus_in_count += 1
            state.client_object_path = self.get_object_path()
            state.engines_by_path[state.client_object_path] = self
            state.epoch += 1

    def do_focus_out(self):
        with state.lock:
            state.has_focus = False
            state.focus_out_count += 1
            state.epoch += 1

    def do_process_key_event(self, keyval, keycode, state_mask):
        with state.lock:
            state.key_events_passed += 1
        # Contract: process_key_event returns False, normal physical typing not intercepted
        return False


_EXE_HASH_CACHE = {}
_EXE_HASH_LOCK = threading.Lock()


def get_peer_creds(conn):
    try:
        so_peercred = getattr(socket, "SO_PEERCRED", 17)
        cred = conn.getsockopt(socket.SOL_SOCKET, so_peercred, struct.calcsize("3i"))
        return struct.unpack("3i", cred)
    except Exception:
        return None, None, None


def get_cached_exe_hash(exe_path):
    if not exe_path or not os.path.isfile(exe_path):
        return None
    try:
        st = os.stat(exe_path)
        cache_key = (exe_path, st.st_mtime_ns, st.st_size)
        with _EXE_HASH_LOCK:
            if cache_key in _EXE_HASH_CACHE:
                return _EXE_HASH_CACHE[cache_key]
        if st.st_size > 200 * 1024 * 1024:
            return None
        h = hashlib.sha256()
        with open(exe_path, "rb") as f:
            while chunk := f.read(65536):
                h.update(chunk)
        digest = h.hexdigest()
        with _EXE_HASH_LOCK:
            _EXE_HASH_CACHE[cache_key] = digest
        return digest
    except Exception:
        return None


def resolve_peer_attribution(conn_id, peer_pid, peer_uid, peer_gid, helper_pid=None):
    if helper_pid is None:
        helper_pid = os.getpid()
    peer_exe = None
    peer_exe_hash = None
    parent_pid = None
    parent_exe = None
    service_lineage = None

    if peer_pid and peer_pid > 0:
        try:
            exe_link = f"/proc/{peer_pid}/exe"
            if os.path.exists(exe_link):
                peer_exe = os.readlink(exe_link)
                peer_exe_hash = get_cached_exe_hash(peer_exe)
        except Exception:
            pass

        try:
            with open(f"/proc/{peer_pid}/status", "r") as f:
                for line in f:
                    if line.startswith("PPid:"):
                        parent_pid = int(line.split()[1])
                        break
        except Exception:
            pass

        if parent_pid and parent_pid > 0:
            try:
                parent_exe_link = f"/proc/{parent_pid}/exe"
                if os.path.exists(parent_exe_link):
                    parent_exe = os.readlink(parent_exe_link)
            except Exception:
                pass

        try:
            with open(f"/proc/{peer_pid}/cgroup", "r") as f:
                cg = f.read().strip()
                for part in cg.split("/"):
                    if part.endswith(".service") or part.endswith(".scope"):
                        service_lineage = part
                        break
                if not service_lineage and cg:
                    service_lineage = cg
        except Exception:
            pass

    return {
        "conn_id": conn_id,
        "peer_pid": peer_pid,
        "peer_uid": peer_uid,
        "peer_gid": peer_gid,
        "helper_pid": helper_pid,
        "protocol_version": 2,
        "peer_executable": peer_exe,
        "peer_executable_hash": peer_exe_hash,
        "parent_pid": parent_pid,
        "parent_executable": parent_exe,
        "service_lineage": service_lineage,
    }


class IBusServer:
    def __init__(self, main_loop, bus, socket_path, engine_name, default_restore):
        self.loop = main_loop
        self.bus = bus
        self.socket_path = socket_path
        self.engine_name = engine_name
        self.default_restore = default_restore
        self.running = True
        self.sock = None
        self.conn_seq = 0
        self.conn_lock = threading.Lock()

    def start(self):
        if os.path.exists(self.socket_path):
            try:
                os.unlink(self.socket_path)
            except OSError:
                pass
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.bind(self.socket_path)
        self.sock.listen(5)

        def accept_loop():
            while self.running:
                try:
                    conn, _ = self.sock.accept()
                except Exception:
                    break
                with self.conn_lock:
                    self.conn_seq += 1
                    conn_id = f"conn-{self.conn_seq}"
                t = threading.Thread(target=self.handle_client, args=(conn, conn_id), daemon=True)
                t.start()

        threading.Thread(target=accept_loop, daemon=True).start()

    def handle_client(self, conn, conn_id=None):
        if conn_id is None:
            with self.conn_lock:
                self.conn_seq += 1
                conn_id = f"conn-{self.conn_seq}"
        peer_pid, peer_uid, peer_gid = get_peer_creds(conn)
        peer_info = resolve_peer_attribution(conn_id, peer_pid, peer_uid, peer_gid, os.getpid())
        try:
            data = conn.recv(65536).decode('utf-8').strip()
            if not data:
                return
            response = self.process_command(data, peer_info=peer_info)
            out_bytes = (json.dumps(response) + "\n").encode('utf-8')
            conn.sendall(out_bytes)
        except BrokenPipeError:
            pass
        except Exception as e:
            try:
                conn.sendall((json.dumps({"ok": False, "error": str(e), "attribution": peer_info}) + "\n").encode('utf-8'))
            except Exception:
                pass
        finally:
            try:
                conn.close()
            except Exception:
                pass

    def process_command(self, line, peer_info=None):
        if line == "PING":
            return {
                "ok": True,
                "engine": self.engine_name,
                "version": 2,
                "capabilities": ["correlation_v1", "peer_attribution_v1", "commit_correlated", "commit_expected_state"],
                "pid": os.getpid(),
                "attribution": peer_info,
            }

        elif line == "HANDSHAKE":
            return {
                "ok": True,
                "version": 2,
                "capabilities": ["correlation_v1", "peer_attribution_v1", "commit_correlated", "commit_expected_state"],
                "pid": os.getpid(),
                "engine": self.engine_name,
                "attribution": peer_info,
            }

        elif line == "STATUS":
            with state.lock:
                return {
                    "ok": True,
                    "enabled": state.enabled,
                    "has_focus": state.has_focus,
                    "focus_in_count": state.focus_in_count,
                    "focus_out_count": state.focus_out_count,
                    "epoch": state.epoch,
                    "key_events_passed": state.key_events_passed,
                    "object_path": state.client_object_path,
                    "engines": list(state.engines_by_path.keys()),
                    "invocation_ordinal": state.invocation_ordinal,
                }

        elif line == "GET_CURRENT_ENGINE":
            engine_name = self.get_global_engine_name()
            return {"ok": True, "engine": engine_name or self.default_restore}

        elif line == "ACTIVATE":
            done_evt = threading.Event()
            res_holder = [None]
            def _set():
                try:
                    self.bus.set_global_engine_async(self.engine_name, -1, None, lambda b, r: done_evt.set())
                except Exception as e:
                    res_holder[0] = str(e)
                    done_evt.set()
            GLib.idle_add(_set)
            done_evt.wait(timeout=2.0)
            if res_holder[0]:
                return {"ok": False, "error": res_holder[0]}
            return {"ok": True, "engine": self.engine_name}

        elif line.startswith("RESTORE "):
            target_engine = line[len("RESTORE "):].strip()
            if not target_engine:
                target_engine = self.default_restore
            done_evt = threading.Event()
            err_holder = [None]
            def _restore():
                try:
                    self.bus.set_global_engine(target_engine)
                except Exception as e:
                    err_holder[0] = str(e)
                finally:
                    done_evt.set()
            GLib.idle_add(_restore)
            done_evt.wait(timeout=2.0)
            if err_holder[0]:
                return {"ok": False, "error": err_holder[0]}
            return {"ok": True, "restored_engine": target_engine}

        elif line == "DEACTIVATE":
            return self.process_command(f"RESTORE {self.default_restore}")

        elif line.startswith("COMMIT_CORRELATED "):
            rest = line[len("COMMIT_CORRELATED "):]
            parts = rest.split(" ", 2)
            if len(parts) != 3:
                return {"ok": False, "error": "INVALID_ARGS", "attribution": peer_info}
            expected_path, op_id, text = parts
            return self.execute_commit(expected_path, text, op_id, cmd_type="commit_correlated", peer_info=peer_info)

        elif line.startswith("COMMIT_WITH_EXPECTED_STATE "):
            rest = line[len("COMMIT_WITH_EXPECTED_STATE "):]
            parts = rest.split(" ", 1)
            if len(parts) != 2:
                return {"ok": False, "error": "INVALID_ARGS", "attribution": peer_info}
            expected_path, text = parts
            return self.execute_commit(expected_path, text, "legacy-expected", cmd_type="commit_expected_state", peer_info=peer_info)

        elif line.startswith("COMMIT_UTF8 "):
            text = line[len("COMMIT_UTF8 "):]
            with state.lock:
                target_path = state.client_object_path
            return self.execute_commit(target_path, text, "legacy-utf8", cmd_type="commit_utf8", peer_info=peer_info)

        elif line == "QUIT":
            self.running = False
            GLib.idle_add(self.loop.quit)
            return {"ok": True, "message": "Quitting", "attribution": peer_info}

        else:
            return {"ok": False, "error": f"Unknown command: {line}", "attribution": peer_info}

    def execute_commit(self, expected_path, text, op_id, cmd_type="commit_correlated", peer_info=None):
        t_now = time.time()
        pid = os.getpid()
        p_info = peer_info or {}
        peer_pid = p_info.get("peer_pid")
        peer_uid = p_info.get("peer_uid")
        peer_gid = p_info.get("peer_gid")
        conn_id = p_info.get("conn_id")
        peer_exe = p_info.get("peer_executable")
        peer_exe_hash = p_info.get("peer_executable_hash")
        parent_pid = p_info.get("parent_pid")
        parent_exe = p_info.get("parent_executable")
        service_lineage = p_info.get("service_lineage")
        proto_version = p_info.get("protocol_version", 2)

        attribution = {
            "command_type": cmd_type,
            "peer_pid": peer_pid,
            "peer_uid": peer_uid,
            "peer_gid": peer_gid,
            "helper_pid": pid,
            "connection_id": conn_id,
            "protocol_version": proto_version,
            "peer_executable": peer_exe,
            "peer_executable_hash": peer_exe_hash,
            "parent_pid": parent_pid,
            "parent_executable": parent_exe,
            "service_lineage": service_lineage,
            "operation_id": op_id,
            "timestamp": t_now,
        }

        # Structural attribution log entry to stderr for correlated and legacy commit commands
        # Contract: Structural-only, length-only, strictly no payload text
        print(
            f"rusty-voice-input: ibus_command_attribution cmd={cmd_type} op_id={op_id} "
            f"peer_pid={peer_pid} peer_uid={peer_uid} peer_gid={peer_gid} helper_pid={pid} "
            f"conn_id={conn_id} proto_version={proto_version} peer_exe={peer_exe or 'unavailable'} "
            f"peer_exe_hash={peer_exe_hash or 'unavailable'} parent_pid={parent_pid} "
            f"parent_exe={parent_exe or 'unavailable'} service={service_lineage or 'unavailable'} "
            f"length={len(text)} ts={t_now:.6f}",
            file=sys.stderr,
            flush=True
        )

        with state.lock:
            if (expected_path is not None and state.client_object_path != expected_path) or \
                    not state.has_focus or \
                    not state.enabled or \
                    state.active_engine is None:
                err_code = "STALE_FOCUS_REJECTED" if expected_path is not None else "FAIL_CLOSED_NO_FOCUS"
                return {
                    "ok": False,
                    "error": err_code,
                    "expected_path": expected_path,
                    "current_path": state.client_object_path,
                    "has_focus": state.has_focus,
                    "enabled": state.enabled,
                    "operation_id": op_id,
                    "helper_pid": pid,
                    "attribution": attribution,
                }
            engine = state.active_engine
            obj_path = state.client_object_path
            state.invocation_ordinal += 1
            ordinal = state.invocation_ordinal
            gen = state.epoch

        committed_evt = threading.Event()
        err_holder = [None]
        duration_holder = [0]

        def _do_commit_action():
            t_begin = time.time()
            t_begin_mono = time.monotonic()
            print(
                f"rusty-voice-input: ibus_commit_invocation_begin op_id={op_id} helper_pid={pid} "
                f"engine_instance={obj_path} engine_generation={gen} ordinal={ordinal} "
                f"length={len(text)} ts={t_begin:.6f}",
                file=sys.stderr,
                flush=True
            )
            status = "success"
            try:
                # Directly around single engine.commit_text() invocation
                ibus_text = IBus.Text.new_from_string(text)
                engine.commit_text(ibus_text)
                with state.lock:
                    state.last_committed_chars = len(text)
            except Exception as err:
                status = "error"
                err_holder[0] = str(err)
            finally:
                t_end = time.time()
                duration_ms = int((time.monotonic() - t_begin_mono) * 1000)
                duration_holder[0] = duration_ms
                print(
                    f"rusty-voice-input: ibus_commit_invocation_end op_id={op_id} helper_pid={pid} "
                    f"engine_instance={obj_path} engine_generation={gen} ordinal={ordinal} "
                    f"status={status} duration_ms={duration_ms} ts={t_end:.6f}",
                    file=sys.stderr,
                    flush=True
                )
                committed_evt.set()

        GLib.idle_add(_do_commit_action)
        if not committed_evt.wait(timeout=2.0):
            return {
                "ok": False,
                "error": "commit timeout after 2000ms",
                "operation_id": op_id,
                "helper_pid": pid,
                "engine_generation": gen,
                "invocation_ordinal": ordinal,
                "object_path": obj_path,
                "commit_duration_ms": 2000,
                "attribution": attribution,
            }
        if err_holder[0]:
            return {
                "ok": False,
                "error": err_holder[0],
                "operation_id": op_id,
                "helper_pid": pid,
                "engine_generation": gen,
                "invocation_ordinal": ordinal,
                "object_path": obj_path,
                "commit_duration_ms": duration_holder[0],
                "attribution": attribution,
            }
        return {
            "ok": True,
            "committed_chars": len(text),
            "object_path": obj_path,
            "helper_pid": pid,
            "engine_generation": gen,
            "invocation_ordinal": ordinal,
            "operation_id": op_id,
            "commit_duration_ms": duration_holder[0],
            "attribution": attribution,
        }

    def get_global_engine_name(self):
        try:
            eng = self.bus.get_global_engine()
            if eng:
                return eng.get_name()
        except Exception:
            pass
        return None


def main():
    parser = argparse.ArgumentParser(description="Rusty Voice Input IBus Delivery Helper")
    parser.add_argument("--socket-path", default=DEFAULT_SOCKET_PATH)
    parser.add_argument("--engine-name", default=DEFAULT_ENGINE_NAME)
    parser.add_argument("--component-name", default=DEFAULT_COMPONENT_NAME)
    parser.add_argument("--default-restore", default=DEFAULT_RESTORE_ENGINE)
    args = parser.parse_args()

    IBus.init()
    bus = IBus.Bus()
    if not bus.is_connected():
        print("[ERROR] Cannot connect to IBus bus", file=sys.stderr, flush=True)
        sys.exit(1)

    loop = GLib.MainLoop()

    def _sig_handler(signum, frame):
        loop.quit()

    try:
        signal.signal(signal.SIGTERM, _sig_handler)
        signal.signal(signal.SIGINT, _sig_handler)
    except Exception:
        pass

    comp = IBus.Component.new(
        args.component_name,
        "Rusty Voice Input Delivery Component",
        "0.1.0",
        "GPL",
        "Rusty Switcher Team",
        "",
        "",
        "ibus",
    )
    engine_desc = IBus.EngineDesc.new(
        args.engine_name,
        "Rusty Voice Delivery Engine",
        "Disposable voice input semantic delivery engine",
        "en",
        "GPL",
        "Rusty Switcher Team",
        "",
        "us",
    )
    comp.add_engine(engine_desc)
    bus.register_component(comp)
    bus.request_name(args.component_name, 0)

    factory = IBus.Factory.new(bus.get_connection())
    factory.add_engine(args.engine_name, DisposableVoiceEngine)

    server = IBusServer(loop, bus, args.socket_path, args.engine_name, args.default_restore)
    server.start()

    initial_engine = server.get_global_engine_name() or args.default_restore

    try:
        loop.run()
    finally:
        try:
            bus.set_global_engine(initial_engine)
        except Exception:
            pass
        if os.path.exists(args.socket_path):
            try:
                os.unlink(args.socket_path)
            except OSError:
                pass


if __name__ == "__main__":
    main()
