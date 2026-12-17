"""Run local stdio, contention, and closed-panel probes without registering MCP."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import ctypes as c
from ctypes import wintypes as w
import json
from pathlib import Path
from queue import Queue
import statistics
import subprocess
import tempfile
from threading import Barrier, Thread
import time


class Mcp:
    def __init__(self, exe, data):
        self.child = subprocess.Popen(
            [exe, "--data-directory", data], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, encoding="utf-8", creationflags=subprocess.CREATE_NO_WINDOW,
        )
        self.messages = Queue()
        self.serial = 0

        def read():
            for line in self.child.stdout:
                self.messages.put(line)
            self.messages.put(None)

        Thread(target=read, daemon=True).start()

    def __enter__(self):
        try:
            protocol = self.request("initialize", {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "lotuspulse-proof", "version": "1"},
            })["protocolVersion"]
            assert protocol == "2025-11-25", protocol
            self.send({"method": "notifications/initialized"})
            return self
        except BaseException:
            self.close()
            raise

    def __exit__(self, *_):
        self.close()

    def close(self):
        if not self.child.stdin.closed:
            self.child.stdin.close()
        try:
            self.child.wait(timeout=8)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait(timeout=5)

    def send(self, fields):
        self.child.stdin.write(json.dumps({"jsonrpc": "2.0", **fields}) + "\n")
        self.child.stdin.flush()

    def request(self, method, params=None):
        self.serial += 1
        self.send({"method": method, "params": params or {}, "id": self.serial})
        limit = time.monotonic() + 15
        while time.monotonic() < limit:
            line = self.messages.get(timeout=max(0.1, limit - time.monotonic()))
            if line is None:
                raise RuntimeError(self.child.stderr.read())
            response = json.loads(line)
            if response.get("id") != self.serial:
                continue
            if "error" in response:
                raise RuntimeError(response["error"])
            return response["result"]
        raise TimeoutError(method)

    def tool(self, name, **arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        assert not result.get("isError"), result["content"]
        if "structuredContent" in result:
            return result["structuredContent"]
        return json.loads(result["content"][0]["text"])


class MemoryCounters(c.Structure):
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [
        (name, c.c_size_t) for name in (
            "peak_ws", "ws", "peak_paged", "paged", "peak_nonpaged", "nonpaged",
            "pagefile", "peak_pagefile",
        )
    ]


kernel = c.WinDLL("kernel32", use_last_error=True)
user = c.WinDLL("user32", use_last_error=True)
psapi = c.WinDLL("psapi", use_last_error=True)
kernel.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
kernel.OpenProcess.restype = w.HANDLE
kernel.CloseHandle.argtypes = [w.HANDLE]
kernel.GetProcessTimes.argtypes = [w.HANDLE, *([c.POINTER(w.FILETIME)] * 4)]
psapi.GetProcessMemoryInfo.argtypes = [w.HANDLE, c.POINTER(MemoryCounters), w.DWORD]
user.SetProcessDpiAwarenessContext.argtypes = [c.c_void_p]
user.SetProcessDpiAwarenessContext(c.c_void_p(-4))  # per-monitor v2, physical pixels
user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
user.GetClassNameW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
user.IsWindowVisible.argtypes = [w.HWND]
user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
user.SendMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
user.SendMessageW.restype = c.c_ssize_t
wnd_enum = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
user.EnumWindows.argtypes = [wnd_enum, w.LPARAM]


def panel(pid):
    found = []

    @wnd_enum
    def visit(window, _):
        window_pid = w.DWORD()
        user.GetWindowThreadProcessId(window, c.byref(window_pid))
        if window_pid.value == pid:
            name = c.create_unicode_buffer(128)
            user.GetClassNameW(window, name, len(name))
            if name.value == "LotusPulse.Panel":
                found.append(window)
        return True

    user.EnumWindows(visit, 0)
    return found[0] if found else None


def memory_cpu(handle):
    born, ended, kernel_time, user_time = [w.FILETIME() for _ in range(4)]
    if not kernel.GetProcessTimes(handle, *(c.byref(x) for x in (born, ended, kernel_time, user_time))):
        raise c.WinError(c.get_last_error())
    counters = MemoryCounters()
    counters.cb = c.sizeof(counters)
    if not psapi.GetProcessMemoryInfo(handle, c.byref(counters), counters.cb):
        raise c.WinError(c.get_last_error())
    cpu_seconds = sum(x.dwHighDateTime * 2**32 + x.dwLowDateTime for x in (kernel_time, user_time)) / 1e7
    return cpu_seconds, counters.ws / 2**20


def listen_for_tray(client, child):
    until = time.monotonic() + 15
    while time.monotonic() < until:
        if child.poll() is not None:
            raise RuntimeError(f"tray exited with code {child.returncode}")
        status = client.tool("lotus_status")
        if (status["source"] == "tray" and status["sampler_pid"] == child.pid
                and status["reading"]["cpu_pct"] is not None and status["activity"]["process_sample_at"]):
            return status
        time.sleep(0.4)
    raise TimeoutError("tray did not publish a live sample")


def verify_status(status, alias):
    reading = status["reading"]
    gpu = reading["gpu"]
    assert status["source"] == alias["source"] == "tray"
    assert reading["cpu_temp_c"] is None or 0 < reading["cpu_temp_c"] <= 125
    for key in ("cpu_pct", "cpu_mhz", "commit_pct", "commit_gb", "commit_limit_gb", "available_gb",
                "disk_free_gb", "disk_total_gb", "disk_mb_s", "power_plan"):
        assert reading[key] is not None, f"no live reading: {key}"
    for key in ("temp_c", "power_w", "utilization_pct", "used_gb", "total_gb"):
        assert gpu[key] is not None, f"no live GPU reading: {key}"
    print(json.dumps({
        "stage": "live", "source": status["source"], "sample_age_secs": status["sample_age_secs"],
        "reading": reading, "models": [m["name"] for m in status["models"]],
        "ollama_available": status["ollama_available"], "keep_awake": status["keep_awake"],
        "gpu_pids": [{k: x[k] for k in ("pid", "name", "gpu_dedicated_gb")}
                     for x in status["activity"]["top_gpu_memory"][:3]],
        "gpu_counter_values_rejected": status["activity"]["gpu_counter_values_rejected"],
        "duplicate_groups": status["duplicates"],
    }), flush=True)


def claim(client, agent, pid=None):
    return client.tool("claim_slot", kind="heavy_build", reason="proof reservation without work",
                       agent=agent, cpu_pct=52, pid=pid)


def verify_contention(exe, data, a, b):
    barrier = Barrier(2)

    def contend(client, name):
        barrier.wait(timeout=10)
        return claim(client, name)

    with ThreadPoolExecutor(max_workers=2) as pool:
        futures = [(pool.submit(contend, client, name), client, name)
                   for client, name in ((a, "client A"), (b, "client B"))]
        results = [(future.result(), client, name) for future, client, name in futures]
    winners = [(result, client, name) for result, client, name in results if result["status"] == "held"]
    losers = [(result, client, name) for result, client, name in results if result["status"] == "busy"]
    assert len(winners) == len(losers) == 1, [x[0] for x in results]
    win, winner, name = winners[0]
    busy, loser, loser_name = losers[0]
    assert busy["holders"][0]["hold_id"] == win["hold"]["hold_id"]
    assert busy["holders"][0]["reason"] == "proof reservation without work"
    assert any(reason.startswith("CPU:") for reason in busy["reasons"]), busy
    assert winner.tool("release_slot", hold_id=win["hold"]["hold_id"])["released"]
    retry = claim(loser, loser_name)
    assert retry["status"] == "held", retry
    assert loser.tool("release_slot", hold_id=retry["hold"]["hold_id"])["released"]
    with Mcp(exe, data) as departing:
        hold = claim(departing, "departing PID", departing.child.pid)
        assert hold["status"] == "held", hold
        occupied = claim(a, "PID exit retry")
        assert occupied["status"] == "busy", occupied
    retry = claim(a, "PID exit retry")
    assert retry["status"] == "held", retry
    assert a.tool("release_slot", hold_id=retry["hold"]["hold_id"])["released"]
    print(json.dumps({"stage": "contention", "winner": name, "busy_reasons": busy["reasons"],
                      "busy_holder": busy["holders"][0]["agent"], "admitted_after_release": True,
                      "admitted_after_pid_exit": True}), flush=True)


def idle(child, duration, visible=False):
    window = panel(child.pid)
    assert window and bool(user.IsWindowVisible(window)) == visible
    handle = kernel.OpenProcess(0x1000, False, child.pid)
    if not handle:
        raise c.WinError(c.get_last_error())
    try:
        start = time.perf_counter()
        first_cpu, first_ws = memory_cpu(handle)
        working_sets = [first_ws]
        while time.perf_counter() - start < duration:
            time.sleep(min(3, max(0, duration - (time.perf_counter() - start))))
            assert child.poll() is None and bool(user.IsWindowVisible(window)) == visible
            last_cpu, working_set = memory_cpu(handle)
            working_sets.append(working_set)
        elapsed = time.perf_counter() - start
    finally:
        kernel.CloseHandle(handle)
    pct = (last_cpu - first_cpu) / elapsed * 100
    print(json.dumps({"stage": "open" if visible else "closed", "wall_seconds": elapsed, "process_cpu_seconds": last_cpu - first_cpu,
                      "one_core_pct": pct, "median_working_set_mib": statistics.median(working_sets),
                      "peak_working_set_mib": max(working_sets), "working_set_samples": len(working_sets)}),
          flush=True)
    if not visible:
        assert pct < 0.5, "idle CPU target missed"


def capture_panel(child, path, theme, open_seconds=0):
    """Capture only this app's window, beyond the virtual desktop, without activation."""
    from PIL import Image

    window = panel(child.pid)
    if not window or user.IsWindowVisible(window):
        raise RuntimeError("expected a closed tray panel")
    user.GetWindowRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
    user.SetWindowPos.argtypes = [w.HWND, w.HWND, c.c_int, c.c_int, c.c_int, c.c_int, w.UINT]
    user.ShowWindow.argtypes = [w.HWND, c.c_int]
    user.PrintWindow.argtypes = [w.HWND, w.HDC, w.UINT]
    user.GetDC.argtypes = [w.HWND]
    user.GetDC.restype = w.HDC
    user.ReleaseDC.argtypes = [w.HWND, w.HDC]
    right = user.GetSystemMetrics(76) + user.GetSystemMetrics(78)  # virtual x + width
    flags = 0x0001 | 0x0004 | 0x0010  # no size, Z-order or activation change
    rect = w.RECT()
    if not user.SetWindowPos(window, None, right + 80, 30, 0, 0, flags):
        raise c.WinError(c.get_last_error())
    if not user.GetWindowRect(window, c.byref(rect)) or rect.left <= right:
        raise RuntimeError("Windows did not position the panel offscreen")
    width, height = rect.right - rect.left, rect.bottom - rect.top

    class BitmapHeader(c.Structure):
        _fields_ = [
            ("size", w.DWORD), ("width", w.LONG), ("height", w.LONG),
            ("planes", w.WORD), ("bits", w.WORD), ("compression", w.DWORD),
            ("image_size", w.DWORD), ("x_ppm", w.LONG), ("y_ppm", w.LONG),
            ("colors", w.DWORD), ("important_colors", w.DWORD),
        ]

    gdi = c.WinDLL("gdi32", use_last_error=True)
    gdi.CreateCompatibleDC.argtypes = [w.HDC]
    gdi.CreateCompatibleDC.restype = w.HDC
    gdi.CreateDIBSection.argtypes = [w.HDC, c.POINTER(BitmapHeader), w.UINT,
                                    c.POINTER(c.c_void_p), w.HANDLE, w.DWORD]
    gdi.CreateDIBSection.restype = w.HBITMAP
    gdi.SelectObject.argtypes = [w.HDC, w.HANDLE]
    gdi.SelectObject.restype = w.HANDLE
    gdi.DeleteDC.argtypes = [w.HDC]
    gdi.DeleteObject.argtypes = [w.HANDLE]

    screen = user.GetDC(None)
    if not screen:
        raise c.WinError(c.get_last_error())
    dc = bitmap = old = None
    try:
        dc = gdi.CreateCompatibleDC(screen)
        if not dc:
            raise c.WinError(c.get_last_error())
        header = BitmapHeader(c.sizeof(BitmapHeader), width, -height, 1, 32)
        pixels = c.c_void_p()
        bitmap = gdi.CreateDIBSection(dc, c.byref(header), 0, c.byref(pixels), None, 0)
        if not bitmap:
            raise c.WinError(c.get_last_error())
        old = gdi.SelectObject(dc, bitmap)
        user.SendMessageW(window, 0x0111, theme, 0)
        user.ShowWindow(window, 4)  # SW_SHOWNOACTIVATE
        user.PostMessageW(window, 0x8001, 0, 0)  # request a render using the latest sample
        time.sleep(0.35)
        if open_seconds:
            # Measure the normal on-screen paint path without activating the panel.
            work = w.RECT()
            if not user.SystemParametersInfoW(0x30, 0, c.byref(work), 0):
                raise c.WinError(c.get_last_error())
            if not user.SetWindowPos(window, None, max(work.left, work.right - width), work.top,
                                     0, 0, 0x0001 | 0x0010):
                raise c.WinError(c.get_last_error())
            idle(child, open_seconds, visible=True)
        if not user.PrintWindow(window, dc, 2):  # PW_RENDERFULLCONTENT
            raise c.WinError(c.get_last_error())
        raster = Image.frombytes("RGB", (width, height), c.string_at(pixels, width * height * 4),
                                 "raw", "BGRX")
        if raster.getcolors(12) is not None:
            raise RuntimeError("offscreen capture was blank or incomplete")
        raster.save(path)
        if theme == 102:
            user.SendMessageW(window, 0x0100, 0x32, 0)  # Details shortcut
            user.FindWindowExW.argtypes = [w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR]
            user.FindWindowExW.restype = w.HWND
            readout = user.FindWindowExW(window, None, "EDIT", None)
            assert readout and user.IsWindowVisible(readout)
            length = user.SendMessageW(readout, 0x000E, 0, 0)
            contents = c.create_unicode_buffer(length + 1)
            user.SendMessageW(readout, 0x000D, length + 1, c.addressof(contents))
            for heading in ["Latest event", "KEEP AWAKE", "RESOURCE HOLDS",
                            "DETECTED MODELS", "DUPLICATE MCP PROCESSES", "STORAGE HOT SPOTS"]:
                assert heading.casefold() in contents.value.casefold(), heading
            user.SendMessageW(window, 0x0100, 0x31, 0)  # Overview shortcut
            print(json.dumps({"stage": "details", "sections_verified": 6}), flush=True)
        print(json.dumps({"stage": "panel", "width_px": width, "height_px": height}), flush=True)
    finally:
        user.ShowWindow(window, 0)
        if dc and old:
            gdi.SelectObject(dc, old)
        if bitmap:
            gdi.DeleteObject(bitmap)
        if dc:
            gdi.DeleteDC(dc)
        user.ReleaseDC(None, screen)


def verify(directory, idle_seconds, panel_png, open_seconds):
    exe = directory / "lotuspulse-mcp.exe"
    tray = directory / "lotuspulse.exe"
    with tempfile.TemporaryDirectory(prefix="lotuspulse-proof-") as scratch, ExitStack() as stack:
        data = Path(scratch)
        a, b = [stack.enter_context(Mcp(exe, data)) for _ in range(2)]
        tools = sorted(tool["name"] for tool in a.request("tools/list")["tools"])
        assert tools == ["check_offload", "claim_slot", "lotus_status", "mac_status",
                         "release_slot", "renew_slot", "slot_status", "why_hot"], tools
        assert a.tool("lotus_status")["source"] == "direct"
        initial = a.tool("slot_status")
        assert initial["limits"] == {"cpu_pct": 85, "vram_pct": 90, "commit_pct": 90, "free_ram_gb": 4}
        assert a.tool("check_offload", kind="python", portable=True, trading_data=False)["decision"] == "local"
        print(json.dumps({"stage": "stdio", "tools": tools, "direct_mode": True, "offload_disabled": True}),
              flush=True)
        child = subprocess.Popen([tray, "--data-directory", data], creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            status = listen_for_tray(a, child)
            verify_status(status, b.tool("mac_status"))
            event = a.tool("why_hot")["event"]
            print(json.dumps({"stage": "history", "cause": event["cause"] if event else None,
                              "models_at_peak": [m["name"] for m in event["models"]] if event else [],
                              "gpu_process_count": len(event["activity"]["top_gpu_memory"]) if event else 0}),
                  flush=True)
            # Scratch reservations are accounting only. Production defaults and workloads stay in place.
            (data / "config.json").write_text(json.dumps({"limits": {
                "vram_pct": 100, "commit_pct": 100, "free_ram_gb": 0, "cpu_pct": 100,
            }}), encoding="utf-8")
            verify_contention(exe, data, a, b)
            hold = claim(a, "keep-awake proof")
            assert hold["status"] == "held", hold
            try:
                until = time.monotonic() + 12
                while time.monotonic() < until:
                    awake = a.tool("lotus_status")["keep_awake"]
                    if awake["active"] and awake["holding_slots"]:
                        break
                    time.sleep(0.5)
                else:
                    raise AssertionError(f"power request was not observed: {awake}")
                print(json.dumps({"stage": "keep_awake", **awake}), flush=True)
            finally:
                a.tool("release_slot", hold_id=hold["hold"]["hold_id"])
            # Exercise event replay with a scratch threshold and normal hardware readings.
            window = panel(child.pid)
            (data / "config.json").write_text('{"gpu_heat_c": 1}', encoding="utf-8")
            user.SendMessageW(window, 0x0111, 100, 0)
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                active = a.tool("lotus_status")["active_events"]
                if any(e["cause"] == "gpu_heat" for e in active):
                    break
                time.sleep(0.25)
            else:
                raise AssertionError("scratch heat threshold did not produce an event")
            (data / "config.json").write_text("{}", encoding="utf-8")
            user.SendMessageW(window, 0x0111, 100, 0)
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                events = a.tool("lotus_status")["active_events"]
                if not any(e["cause"] == "gpu_heat" for e in events):
                    break
                time.sleep(0.25)
            else:
                raise AssertionError("scratch heat event did not close")
            recorded = [json.loads(line) for line in (data / "heatlog.jsonl").read_text().splitlines()]
            finished = next(e for e in reversed(recorded) if e["cause"] == "gpu_heat" and not e["active"])
            replay = a.tool("why_hot", at=str(finished["peak_at"]))["event"]
            assert replay and replay["start"] <= finished["peak_at"] <= replay["end"]
            print(json.dumps({"stage": "replay", "scratch_heat_threshold_c": 1,
                              "peak_gpu_c": finished["peak"]["gpu"]["temp_c"],
                              "event_returned": replay["cause"]}), flush=True)
            if idle_seconds:
                time.sleep(8)
                idle(child, idle_seconds)
            if panel_png:
                # Restore the real sensor limits after the isolated contention test.
                (data / "config.json").write_text("{}", encoding="utf-8")
                capture_panel(child, panel_png, 102, open_seconds)
                capture_panel(child, panel_png.with_name("panel-light.png"), 101)
        finally:
            if child.poll() is None:
                if window := panel(child.pid):
                    user.PostMessageW(window, 0x0111, 2, 0)  # WM_COMMAND, Quit
                try:
                    child.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait(timeout=5)
    assert child.returncode == 0, f"tray did not exit normally: {child.returncode}"
    print(json.dumps({"stage": "cleanup", "tray_exit_code": child.returncode,
                      "tray_bytes": tray.stat().st_size, "mcp_bytes": exe.stat().st_size}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-directory", type=Path, default=Path("target/release"))
    parser.add_argument("--idle-seconds", type=int, default=125)
    parser.add_argument("--panel-png", type=Path, help="optional offscreen capture using Pillow")
    parser.add_argument("--open-seconds", type=int, default=65)
    args = parser.parse_args()
    assert args.idle_seconds == 0 or args.idle_seconds >= 120
    assert args.open_seconds == 0 or args.open_seconds >= 60
    verify(args.bin_directory.resolve(), args.idle_seconds, args.panel_png, args.open_seconds)
