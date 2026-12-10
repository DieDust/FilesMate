"""Paired Windows benchmark for the 100,000-file directory view.

Run with Python 3.11+ and CUA Driver on an interactive Windows desktop.
Use full installed application directories, the same desktop, and a type-icon
SQLite cache saved by FilesMate on this machine. Example:

  python installer/tools/benchmark_directory.py --baseline OLD/filesmate-rust.exe --candidate NEW/filesmate-rust.exe --cache-seed data/windows-icon-cache-v1/types.sqlite3 --driver PATH/cua-driver.exe --workspace C:/FilesMate-QA/bench --label before-after

The first-frame, row and Page Down timings are observations at CUA Driver
sampling granularity. They include the observer cost and may trail presentation.
"""
import argparse
import ctypes
from ctypes import wintypes
from hashlib import file_digest
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import time

FILE_COUNT = 100_000
EXTENSIONS = ("pdf", "docx", "webp", "xlsx", "txt", "wav", "log", "fcstd")
SESSION = "filesmate-directory-benchmark"
CLOSE = """
const state = await cua.call("get_window_state", {
    pid, window_id, query: "Close window", tree_format: "elements", include_screenshot: false,
});
const button = state.elements.find(element => element.label === "Close window");
if (!button) throw new Error("The owned window has no Close button");
await cua.call("click", {pid, window_id, element_token: button.element_token});
"""

OBSERVE = """
const elapsed = () => Date.now() - started;
let window;
while (!window && elapsed() < 20000) {
    const state = await cua.call("list_windows", {pid});
    const candidates = state.windows.filter(window => window.is_on_screen && window.title.endsWith("FilesMate"));
    if (candidates.length > 1) throw new Error("Expected exactly one main benchmark window");
    window = candidates[0];
    if (!window) await cua.sleep(20);
}
if (!window) throw new Error("The benchmark window did not appear");
const target = {pid, window_id: window.window_id};
const read = (extra = {}) => cua.call("get_window_state", {
    ...target, query: "fmbench-|items", tree_format: "both", max_elements: 220,
    include_screenshot: false, ...extra,
});
const row = state => state.elements.find(item => item.role === "ListItem" && item.label?.startsWith("fmbench-"));
const complete = state => state.tree_markdown?.includes("100000 items");
const frame = read({include_screenshot: true, screenshot_out_file: firstFrame}).then(state => ({
    ms: elapsed(), saved: state.screenshot_file_path, width: state.screenshot_width, height: state.screenshot_height,
}));
let state = await read();
while (!row(state) && elapsed() < 30000) {
    await cua.sleep(20);
    state = await read();
}
if (!row(state)) throw new Error("No file names found");
const firstRowsMs = elapsed();
const initial = read({include_screenshot: true, screenshot_out_file: firstRows});
while (!complete(state) && elapsed() < 30000) {
    await cua.sleep(20);
    state = await read();
}
if (!complete(state)) throw new Error("The full fixture count never appeared");
const fullCountMs = elapsed();
const firstScreen = await frame;
if (!firstScreen.saved || !firstScreen.width) throw new Error("First window capture failed");
const initialState = await initial;
await cua.sleep(450);
const settled = await read({include_screenshot: true, screenshot_out_file: settledRows});
if (row(initialState)?.label !== row(settled)?.label || !settled.screenshot_file_path) {
    throw new Error("First and settled icon captures do not show the same rows");
}
await cua.call("click", {...target, element_token: row(settled).element_token});
state = await read();
const pageDown = [];
for (let i = 0; i < steps; i++) {
    const before = row(state).label;
    const input = Date.now();
    const sent = cua.call("press_key", {...target, key: "pagedown"});
    let attempts = 0;
    do {
        state = await read();
        attempts++;
        if (row(state) && row(state).label !== before) break;
    } while (attempts < 12);
    const observed = Date.now() - input;
    await sent;
    const after = row(state)?.label;
    if (!after || after <= before) throw new Error("Page Down did not reach a later row");
    pageDown.push({before, after, observation_ms: observed, attempts});
}
return {
    ...target, window_bounds: window.bounds, first_frame_ms: firstScreen.ms,
    first_rows_ms: firstRowsMs, full_count_ms: fullCountMs, page_down: pageDown,
};
"""


def driver_call(driver, tool, arguments):
    command = [str(driver), "call", tool, json.dumps({**arguments, "session": SESSION}, ensure_ascii=True)]
    result = subprocess.run(command, capture_output=True, timeout=65, text=True, encoding="utf-8")
    if result.returncode:
        raise RuntimeError((result.stderr or result.stdout)[-8000:])
    reply = json.loads(result.stdout)
    if reply.get("ok") is False or reply.get("isError"):
        raise RuntimeError(json.dumps(reply, ensure_ascii=False))
    return reply


def script(driver, source, **variables):
    declarations = "".join(f"const {name}={json.dumps(value, ensure_ascii=True)};\n"
                           for name, value in variables.items())
    response = driver_call(driver, "run_script", {
        "script": declarations + source, "timeout_ms": 60000, "max_calls": 500,
    })
    return response["value"]


def file_hash(path):
    with path.open("rb") as source:
        return file_digest(source, "sha256").hexdigest()


def fixture_names():
    return {f"fmbench-{idx:06}.{EXTENSIONS[idx % len(EXTENSIONS)]}" for idx in range(FILE_COUNT)}


def prepare_fixture(workspace):
    fixture = workspace / "100000-files"
    fixture.mkdir(exist_ok=True)
    names = fixture_names()
    actual = set()
    for entry in os.scandir(fixture):
        if entry.name not in names or not entry.is_file(follow_symlinks=False) or entry.stat().st_size:
            raise ValueError(f"Unexpected benchmark fixture entry {entry.path}")
        actual.add(entry.name)
    for name in sorted(names - actual):
        (fixture / name).touch(exist_ok=False)
    return fixture


class MemoryCounters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
            "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage",
            "PagefileUsage", "PeakPagefileUsage",
        )
    ]


def memory(pid):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.argtypes = wintypes.DWORD, wintypes.BOOL, wintypes.DWORD
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    get_memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_memory.argtypes = wintypes.HANDLE, ctypes.POINTER(MemoryCounters), wintypes.DWORD
    handle = kernel.OpenProcess(0x0410, False, pid)
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        counters = MemoryCounters()
        counters.cb = ctypes.sizeof(counters)
        if not get_memory(handle, ctypes.byref(counters), counters.cb):
            raise ctypes.WinError(ctypes.get_last_error())
        return {"peak_working_set_bytes": counters.PeakWorkingSetSize,
                "working_set_after_scroll_bytes": counters.WorkingSetSize}
    finally:
        kernel.CloseHandle(handle)


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


class SecurityAttributes(ctypes.Structure):
    _fields_ = [("length", wintypes.DWORD), ("descriptor", ctypes.c_void_p),
                ("inherit", wintypes.BOOL)]


def seed_icon_cache(source, destination):
    # The cache lives in a protected directory. Copy its descriptor at creation,
    # since changing an inherited ACL can alter the Windows protection flags.
    security = ctypes.WinDLL("advapi32", use_last_error=True)
    read_acl = security.GetFileSecurityW
    read_acl.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD,
                         ctypes.POINTER(wintypes.DWORD))
    required = wintypes.DWORD()
    read_acl(str(source.parent), 4, None, 0, ctypes.byref(required))
    descriptor = ctypes.create_string_buffer(required.value)
    if not read_acl(str(source.parent), 4, descriptor, required, ctypes.byref(required)):
        raise ctypes.WinError(ctypes.get_last_error())
    create_directory = ctypes.WinDLL("kernel32", use_last_error=True).CreateDirectoryW
    create_directory.argtypes = wintypes.LPCWSTR, ctypes.POINTER(SecurityAttributes)
    attrs = SecurityAttributes(ctypes.sizeof(SecurityAttributes), ctypes.addressof(descriptor), False)
    if not create_directory(str(destination), ctypes.byref(attrs)):
        raise ctypes.WinError(ctypes.get_last_error())
    shutil.copyfile(source, destination / "types.sqlite3")


def sample(args, fixture, case, exe):
    for name in ("data/settings-v1", "local", "roaming",
                 "temp", "index-fixture"):
        (case / name).mkdir(parents=True)
    data = case / "data"
    seed_icon_cache(args.cache_seed, data / "windows-icon-cache-v1")
    write_json(data / "settings-v1/settings.json", {
        "schema": 18, "revision": 1, "preferences": {
            "language": "en-US", "use_system_file_icons": True, "background_opacity": 100,
            "runtime": {"keep_background_after_close": False, "show_tray_icon": False},
            "navigation": {"initialized": True, "restore": False, "tabs": []},
            "view": {"mode": "Details", "thumbnails": {"folders": False, "images": False, "videos": False}},
            "search_launcher_enabled": False, "dialog_companion_enabled": False,
            "filesmate_update_v1": {"auto_check": False, "auto_install": False},
            "native_filename_roots_v1": [str(case / "index-fixture")],
        },
    })
    env = dict(os.environ, LOCALAPPDATA=str(case / "local"), APPDATA=str(case / "roaming"),
               TEMP=str(case / "temp"), TMP=str(case / "temp"))
    started = time.time_ns() // 1_000_000
    with (case / "app.log").open("wb") as log:
        proc = subprocess.Popen([exe, "--data-dir", data, "--open", fixture],
                                cwd=exe.parent, stdout=log, stderr=subprocess.STDOUT, env=env)
    write_json(case / "launch.json", {"pid": proc.pid, "exe": str(exe), "data": str(data)})
    result = {}
    try:
        result = script(args.driver, OBSERVE, pid=proc.pid, started=started,
                        firstFrame=str(case / "first-frame.png"), firstRows=str(case / "first-rows.png"),
                        settledRows=str(case / "settled-rows.png"), steps=args.scroll_steps)
        result.update(memory(proc.pid))
    finally:
        try:
            windows = driver_call(args.driver, "list_windows", {"pid": proc.pid})["windows"]
            exact = [window for window in windows if window["pid"] == proc.pid and window["is_on_screen"]
                     and window["title"].endswith("FilesMate")]
            if proc.poll() is None and len(exact) == 1:
                script(args.driver, CLOSE, pid=proc.pid, window_id=exact[0]["window_id"])
            proc.wait(timeout=8)
            result["closed_normally"] = proc.returncode == 0
        except (RuntimeError, subprocess.SubprocessError) as error:
            result["close_error"] = str(error)
        finally:
            if proc.poll() is None:
                proc.terminate()  # Popen owns the exact process handle.
                proc.wait(timeout=8)
            result["process_exited"] = proc.poll() is not None
            write_json(case / "result.json", result)
    return result


def nearest_rank(values, p):
    return sorted(values)[math.ceil(p * len(values)) - 1]


def summarize(samples):
    scroll = [step["observation_ms"] for sample in samples for step in sample["page_down"]]
    return {
        "runs": len(samples),
        "scroll_actions": len(scroll),
        "first_frame_median_ms": statistics.median(sample["first_frame_ms"] for sample in samples),
        "first_rows_median_ms": statistics.median(sample["first_rows_ms"] for sample in samples),
        "full_count_median_ms": statistics.median(sample["full_count_ms"] for sample in samples),
        "page_down_p90_ms": nearest_rank(scroll, 0.9),
        "peak_working_set_median_mib": statistics.median(sample["peak_working_set_bytes"]
                                                        for sample in samples) / 1024**2,
        "peak_working_set_max_mib": max(sample["peak_working_set_bytes"] for sample in samples) / 1024**2,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("baseline", "candidate", "cache-seed", "driver", "workspace"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--scroll-steps", type=int, default=20)
    args = parser.parse_args()
    if os.name != "nt" or not (1 <= args.rounds <= 12 and 1 <= args.scroll_steps <= 30):
        parser.error("Windows, 1–12 rounds, and 1–30 scroll steps are required")
    if not args.label.replace("-", "").replace("_", "").isalnum():
        parser.error("Use a new alphanumeric label with optional hyphens or underscores")
    for name in ("baseline", "candidate", "cache_seed", "driver"):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    workspace = args.workspace.resolve()
    workspace.mkdir(parents=True, exist_ok=True)
    out = workspace / args.label
    out.mkdir()
    fixture = prepare_fixture(workspace)
    builds = {"baseline": args.baseline, "candidate": args.candidate}
    evidence = {
        "fixture": str(fixture), "fixture_count": FILE_COUNT, "cache_seed_sha256": file_hash(args.cache_seed),
        "builds": {label: {"exe": str(exe), "sha256": file_hash(exe)} for label, exe in builds.items()},
        "samples": {"baseline": [], "candidate": []},
    }
    for i in range(args.rounds):
        order = builds if i % 2 == 0 else reversed(builds)
        for label in order:
            print(f"Round {i + 1}: {label}", flush=True)
            result = sample(args, fixture, out / f"{i + 1}-{label}", builds[label])
            evidence["samples"][label].append(result)
            write_json(out / "comparison.json", evidence)
            if not result.get("closed_normally"):
                raise RuntimeError(f"Check exit evidence for round {i+1}, {label}")
            time.sleep(0.5)
    evidence["summary"] = {label: summarize(samples) for label, samples in evidence["samples"].items()}
    write_json(out / "comparison.json", evidence)
    print(json.dumps(evidence["summary"], indent=2))


if __name__ == "__main__":
    main()
