"""A small W3C WebDriver client for the Linux desktop gate (tauri-driver + WebKitWebDriver).

Standard library only: the gate runs it with the system Python inside a network and mount
namespace in which the build machine's pixi environment is hidden, so the app under test can use
only what its package installed.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import socket
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path


class WebDriverError(RuntimeError):
    pass


class Session:
    def __init__(self, base: str, sid: str) -> None:
        self.base, self.sid = base, sid

    # --- protocol ---------------------------------------------------------------------------
    def _req(self, method: str, path: str, body: dict | None = None, timeout: float = 120) -> object:
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"{self.base}/session/{self.sid}{path}", data=data, method=method,
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                return json.loads(r.read() or b"{}").get("value")
        except urllib.error.HTTPError as e:
            raise WebDriverError(f"{method} {path}: {e.read().decode(errors='replace')[:800]}") from None

    def js(self, script: str, *args: object, timeout: float = 120) -> object:
        """Run a function body synchronously in the page; `return` gives the result."""
        return self._req("POST", "/execute/sync", {"script": script, "args": list(args)}, timeout)

    def js_async(self, script: str, *args: object, timeout: float = 300) -> object:
        """Run an async expression body: `args` are arguments[0..], the result is awaited."""
        wrapped = ("const done = arguments[arguments.length - 1]; const args = Array.from(arguments).slice(0, -1);"
                   f"(async () => {{ {script} }})().then((v) => done({{ok: v}}), (e) => done({{err: String(e && e.message || e)"
                   " + (e && e.code ? ' [' + e.code + ']' : '')}));")
        self._req("POST", "/timeouts", {"script": int(timeout * 1000)})
        r = self._req("POST", "/execute/async", {"script": wrapped, "args": list(args)}, timeout + 30)
        if isinstance(r, dict) and "err" in r:
            raise WebDriverError(r["err"])
        return r.get("ok") if isinstance(r, dict) else r

    def invoke(self, cmd: str, args: dict | None = None, timeout: float = 300) -> object:
        """Call a Tauri command, as the app's own transport does."""
        return self.js_async("return await window.__TAURI_INTERNALS__.invoke(args[0], args[1]);", cmd, args or {},
                             timeout=timeout)

    def wait(self, script: str, *args: object, timeout: float = 60, what: str = "") -> object:
        t0 = time.time()
        last: object = None
        while time.time() - t0 < timeout:
            try:
                last = self.js(script, *args)
            except WebDriverError as e:
                last = str(e)
                if "no such window" in last or "invalid session id" in last:
                    raise
            else:
                if last:
                    return last
            time.sleep(0.25)
        raise WebDriverError(f"timed out after {timeout:.0f} s waiting for {what or script[:120]} (last: {str(last)[:200]})")

    def element(self, css: str) -> str:
        r = self._req("POST", "/element", {"using": "css selector", "value": css})
        return next(iter(r.values()))  # type: ignore[union-attr]

    def click(self, css: str) -> None:
        self._req("POST", f"/element/{self.element(css)}/click", {})

    def type_into(self, css: str, text: str, clear: bool = True) -> None:
        el = self.element(css)
        if clear:
            self._req("POST", f"/element/{el}/clear", {})
        self._req("POST", f"/element/{el}/value", {"text": text})

    def actions(self, *steps: dict) -> None:
        self._req("POST", "/actions", {"actions": list(steps)})
        self._req("DELETE", "/actions")

    def mouse_click(self, x: float, y: float) -> None:
        self.actions({"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
            {"type": "pointerMove", "x": int(round(x)), "y": int(round(y)), "origin": "viewport", "duration": 0},
            {"type": "pointerDown", "button": 0}, {"type": "pause", "duration": 60}, {"type": "pointerUp", "button": 0}]})

    def mouse_drag(self, a: tuple[float, float], b: tuple[float, float], steps: int = 8) -> None:
        moves = [{"type": "pointerMove", "x": int(round(a[0] + (b[0] - a[0]) * i / steps)),
                  "y": int(round(a[1] + (b[1] - a[1]) * i / steps)), "origin": "viewport", "duration": 30}
                 for i in range(1, steps + 1)]
        self.actions({"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
            {"type": "pointerMove", "x": int(round(a[0])), "y": int(round(a[1])), "origin": "viewport", "duration": 0},
            {"type": "pointerDown", "button": 0}, *moves, {"type": "pointerUp", "button": 0}]})

    def keys(self, *keys: str) -> None:
        acts = []
        for k in keys:
            acts += [{"type": "keyDown", "value": k}, {"type": "keyUp", "value": k}]
        self.actions({"type": "key", "id": "keyboard", "actions": acts})

    def screenshot(self, out: Path) -> Path:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(base64.b64decode(str(self._req("GET", "/screenshot"))))
        return out

    def close(self) -> None:
        try:
            self._req("DELETE", "", timeout=30)
        except Exception:  # noqa: BLE001 - the app may already have closed its window
            pass


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Driver:
    """tauri-driver in front of WebKitWebDriver; one app launch per `session()`."""

    def __init__(self, env: dict, log: Path) -> None:
        exe = shutil.which("tauri-driver", path=env.get("PATH")) or str(Path.home() / ".cargo" / "bin" / "tauri-driver")
        native = shutil.which("WebKitWebDriver", path=env.get("PATH")) or "/usr/bin/WebKitWebDriver"
        self.port, native_port = free_port(), free_port()
        log.parent.mkdir(parents=True, exist_ok=True)
        self.log = open(log, "a", encoding="utf-8")
        self.proc = subprocess.Popen([exe, "--port", str(self.port), "--native-port", str(native_port),
                                      "--native-driver", native], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        self.base = f"http://127.0.0.1:{self.port}"
        t0 = time.time()
        while time.time() - t0 < 30:
            try:
                with urllib.request.urlopen(f"{self.base}/status", timeout=2):
                    return
            except Exception:  # noqa: BLE001
                time.sleep(0.2)
        raise WebDriverError("tauri-driver did not start")

    def session(self, application: str, args: list[str] | None = None, timeout: float = 180) -> Session:
        caps = {"capabilities": {"alwaysMatch": {"browserName": "wry",
                                                 "tauri:options": {"application": application, "args": args or []}}}}
        req = urllib.request.Request(f"{self.base}/session", data=json.dumps(caps).encode(), method="POST",
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                v = json.loads(r.read())["value"]
        except urllib.error.HTTPError as e:
            raise WebDriverError(f"new session: {e.read().decode(errors='replace')[:800]}") from None
        return Session(self.base, v["sessionId"])

    def stop(self) -> None:
        self.proc.terminate()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.log.close()


def app_pids(name: str = "solvor-desktop") -> list[int]:
    out = subprocess.run(["pgrep", "-f", name], capture_output=True, text=True).stdout.split()
    return [int(p) for p in out if int(p) != os.getpid()]
