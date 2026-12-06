"""Check the packaged desktop, launcher, live search, and normal exit."""

import ctypes
from ctypes import wintypes as win
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import psutil


USER32 = ctypes.WinDLL("user32", use_last_error=True)
USER32.GetWindowThreadProcessId.argtypes = (win.HWND, ctypes.POINTER(win.DWORD))
USER32.PostMessageW.argtypes = (win.HWND, win.UINT, win.WPARAM, win.LPARAM)
USER32.PostThreadMessageW.argtypes = (win.DWORD, win.UINT, win.WPARAM, win.LPARAM)
HOTKEY = "Ctrl+Alt+Shift+F5"


def wait_for(check, detail, seconds=45):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(.2)
    raise TimeoutError(detail)


def load(path):
    try:
        return json.loads(path.read_bytes())
    except (OSError, ValueError):
        return {}


def window_owner(hwnd):
    pid = win.DWORD()
    USER32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return pid.value


def active_processes(executable, data):
    result = []
    for path in (data / "lifecycle").glob("process-*.json"):
        state = load(path)
        if state.get("phase") not in ("running", "background", "exiting"):
            continue
        if (Path(state["executable"].removeprefix("\\\\?\\")) != executable
                or Path(state["data_directory"].removeprefix("\\\\?\\")) != data):
            continue
        try:
            process = psutil.Process(state["pid"])
            if Path(process.exe()).resolve() == executable:
                result.append((state, process, path))
        except (OSError, psutil.Error):
            continue
    return result


def result_names(hwnd):
    script = r"""
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        Add-Type -AssemblyName UIAutomationClient
        $root = [Windows.Automation.AutomationElement]::FromHandle([IntPtr][long]$env:FILESMATE_SMOKE_HWND)
        $items = foreach ($element in $root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
            try { [string]$element.Current.Name } catch { }
        }
        ConvertTo-Json -InputObject @($items) -Compress
    """
    try:
        output = subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
                                         env=dict(os.environ, FILESMATE_SMOKE_HWND=str(hwnd)), timeout=8)
        return set(json.loads(output))
    except (subprocess.SubprocessError, ValueError):
        return set()


def verify(executable, scratch, *, portable=False):
    executable = executable.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="preview-smoke-", dir=scratch) as name:
        fixture = Path(name).resolve(strict=True)
        if portable:
            data = executable.parent / "FilesMateData"
            settings = data / "settings-v1"
            profile_args = []  # Exercise the ZIP's marker with no profile overrides.
        else:
            data, settings = fixture / "data", fixture / "settings"
            profile_args = ["--settings-dir", settings, "--data-dir", data]
        roots = [fixture / "east", fixture / "west"]
        samples = {"fm-packaging-east.txt", "fm-packaging-west.txt"}
        for root in roots:
            root.mkdir()
            (root / f"fm-packaging-{root.name}.txt").write_text("FilesMate packaging fixture\n", encoding="utf-8")
        settings.mkdir(parents=portable)
        (settings / "settings.json").write_text(json.dumps({"schema": 17, "revision": 1, "preferences": {
            "language": "en-US",
            "runtime": {"keep_background_after_close": True, "hardware_rendering": False},
            "search": {"global_hotkey": HOTKEY},
            "navigation": {"initialized": True, "restore": False, "tabs": []},
            "filesmate_update_v1": {"auto_check": False},
            "native_filename_roots_v1": [str(root) for root in roots],
        }}), encoding="utf-8")
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("FM_", "FILESMATE_", "GPUI_", "ONEDRIVE"))}
        for variable, directory in (("LOCALAPPDATA", "local"), ("APPDATA", "roaming"), ("TEMP", "temp")):
            path = fixture / directory
            path.mkdir()
            env[variable] = str(path)
        env["TMP"] = env["TEMP"]
        log = scratch / ("portable-smoke.log" if portable else "desktop-smoke.log")
        with log.open("wb") as output:
            process = subprocess.Popen([executable, *profile_args, "--open", roots[0]],
                                       cwd=executable.parent, env=env, stdout=output, stderr=subprocess.STDOUT)

        def running():
            if process.poll() is not None:
                raise RuntimeError(f"The staged desktop exited with {process.returncode}. See {log.name}.")
            active = active_processes(executable, data)
            if not active:
                return None
            if len(active) != 1 or active[0][0]["role"] != "combined" or active[0][0]["pid"] != process.pid:
                raise RuntimeError("The packaged file manager and launcher must share one process.")
            return active[0]

        def ready():
            entry = running()
            if (entry and any(window["visible"] for window in entry[0]["windows"])
                    and (entry[0].get("tray") or {}).get("ready")
                    and (entry[0].get("quick_hotkey") or {}).get("registered")):
                return entry

        try:
            state, _, receipt = wait_for(ready, "The desktop, tray, and shortcut did not start")
            manager = next(window["hwnd"] for window in state["windows"] if window["visible"])
            assert window_owner(manager) == process.pid
            assert USER32.PostMessageW(manager, 0x0010, 0, 0)  # WM_CLOSE

            def resident():
                entry = running()
                return (entry and entry[0]["phase"] == "background" and not entry[0]["windows"]
                        and window_owner(manager) == 0)

            wait_for(resident, "The main window was not released while retaining background search")
            hotkey = state["quick_hotkey"]
            assert hotkey["binding"] == HOTKEY
            assert USER32.PostThreadMessageW(hotkey["thread"], 0x0312, 0x4D46, (0x74 << 16) | 7)

            def popup():
                live = running()
                if live:
                    return next((window["hwnd"] for window in live[0]["windows"]
                                 if window["visible"] and window_owner(window["hwnd"]) == process.pid), None)
                return None

            window = wait_for(popup, "The launcher's hotkey did not open search")
            for char in "fm-packaging-":
                assert USER32.PostMessageW(window, 0x0102, ord(char), 1)
            wait_for(lambda: samples <= result_names(window), "The filename search did not find both fixture roots", 75)
            tray = state["tray"]["owner_window"]
            assert window_owner(tray) == process.pid
            assert USER32.PostMessageW(tray, 0x0111, 2, 0)
            assert process.wait(timeout=25) == 0
            wait_for(lambda: load(receipt).get("phase") == "exited", "Missing normal shutdown receipt", 15)
            if portable:
                installed_profile = fixture / "local" / "FilesMate" / "profiles" / "native-default"
                if installed_profile.exists():
                    raise RuntimeError("The portable package created an installed profile")
                print("Verified portable profile alongside the extracted application", flush=True)
            print("Verified single-process desktop and launcher, background filename search, and normal exit", flush=True)
        finally:
            for _, child, _ in active_processes(executable, data):
                child.terminate()
                child.wait(timeout=10)
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)
