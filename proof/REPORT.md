# LotusPulse release verification

The tested implementation is `e079a9787062f1bd630b48008c3aeb7e9cf56f2e`, authored by blurxy. This report and the captures are in the following proof commit.

## Windows tray

| Measurement | Closed | Open on screen |
| --- | ---: | ---: |
| Elapsed | 125.000 s | 65.000 s |
| Kernel + user CPU time | 0.3125 s | 0.390625 s |
| Percent of one logical core | **0.250%** | **0.601%** |
| Working set, median | 44.68 MiB | 45.54 MiB |
| Working set, peak | 45.11 MiB | 45.69 MiB |
| Process samples | 43 | 23 |

Windows process counters covered the proof tray PID. The harness checked window visibility throughout each interval. The open measurement used the normal visible dashboard on the primary screen without taking focus. The closed result passes the 0.5% one-core target.

[Dark panel](panel-dark.png) · [Light panel](panel-light.png) · [Tray glyphs at 16 px](tray-states.png)

Both panels are 720 × 855 physical pixels, captured directly from the release window with `PrintWindow`. The curves use the preceding three minutes of real samples. The tray image presents the production icon pixels at native size, from left to right as calm, busy, hot and memory pressure. Only the panel images are window captures.

The application keeps the existing Win32 message loop and GDI renderer. A three-minute bounded sample queue continues while the dashboard is hidden. Visible paints reuse the bitmap, device context, fonts, number-formatting buffer and UTF-16 storage. The details pane retains a text buffer and supports selection and scrolling. Native menus handle settings and DWM supplies the themed window frame. This avoids an additional UI runtime and gives the chart the same cadence as the sampler. The design uses solid surfaces for contrast in both themes. MacPulse was the visual reference. The Windows rendering code and artwork are original.

## Build and protocol

The x64 MSVC clean build used one Cargo compiler job, a fresh target directory, the locked offline dependency graph, and AMD Monitoring SDK 3.1.1.5478 headers. Source path remapping removed the Windows user profile prefix from release diagnostics. Both binaries contain the compiled stage-two bridge.

| Executable | Release size | SHA-256 |
| --- | ---: | --- |
| `lotuspulse.exe` | 1,629,696 bytes | `556b10998680ace3eb9acae73e8f90b5f54e4ad91189b547e5fb43ad58b9d850` |
| `lotuspulse-mcp.exe` | 3,856,384 bytes | `4eb52a816e69bd75cb528ba69428e978329343188c054d1d99518925127d5679` |

**12 of 12 Rust tests passed** across the shared core and tray. Cases cover chart expiry, duplicate-second samples, tray glyphs, quoting the installed startup path, temperature fallback, weighted admission, expiry, concurrent claims and advisor behavior.

The isolated stdio client negotiated MCP, enumerated all seven tools, exercised direct and tray-backed sensor reads, and verified the compatibility alias. Simultaneous claims from two clients admitted one and returned the conflicting holder to the other. Release and process exit both freed a reservation. An admitted test hold activated the Windows keep-awake request.

The replay probe used a 1 °C threshold **only in the temporary proof profile**. A real 33 °C GPU reading generated an event without a heat workload. Restoring the normal policy closed it and `why_hot` returned its peak. The harness navigated to Details and verified the event, keep-awake, budget, model, duplicate-process and storage sections in the native control. Theme switches used the app's settings commands. All proof processes exited and the scratch profile was removed.

To reproduce in an x64 Visual Studio developer shell, set `RYZEN_MONITORING_INCLUDE` to the public SDK headers and `CARGO_TARGET_DIR` to a fresh directory. Python with Pillow is required for window captures.

```powershell
cargo test --workspace --locked --offline
cargo build --workspace --release --locked --offline
python proof/verify.py --bin-directory "$env:CARGO_TARGET_DIR/release" --idle-seconds 125 --open-seconds 65 --panel-png proof/panel-dark.png
```

## Ryzen package temperature

The bridge uses AMD's header-defined `GetPlatform`, `GetIDeviceManager`, `GetDevice(dtCPU, 0)` and `GetCPUParameters` interfaces. It reads `CPUParameters::dTemperature` only on SDK success. It checks for a running driver, validates the runtime major and minor version, restricts DLL search to protected installation locations, limits readings to once per second, and backs off for a minute on failure. Invalid or absent readings leave the CPU stress proxy available. [AMD Ryzen Master Monitoring SDK](https://www.amd.com/en/developer/ryzen-master-monitoring-sdk.html)

On this machine the CNext runtime identifies itself as 3.0.1.4505 and exposes a different platform entry point. The public Monitoring SDK is absent. Windows returned service error 1060 for `AMDRyzenMasterDriverV32`. The release correctly returned no CPU temperature while continuing to report utility, frequency and power plan. A live CPU-temperature reading remains unverified.

The existing disabled task `\AMDRyzenMasterSDKTask` runs AMD's CNext `CPUMetricsServer.exe`. Its exact enable command is `Enable-ScheduledTask -TaskPath '\' -TaskName 'AMDRyzenMasterSDKTask'`. Enabling the task alone does not install the public SDK or its driver. If the approved AMD Monitoring SDK 3.1 is installed and its driver service exists but is stopped, its administrator start command is `sc.exe start AMDRyzenMasterDriverV32`. Neither command was run. A new tray session can check the provider immediately after activation.

## Local installation and release scrub

The verified tray was installed at `~/.local/bin/lotuspulse.exe`. Exactly one installed tray, PID 10084, was running and publishing current readings. The application's own login setting enabled the per-user Run value. A separate `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v LotusPulse` confirmed `REG_SZ` and the quoted absolute path to that executable. The check did not require a logoff.

The running `lotuspulse-mcp.exe` at PID 49268 held the installed server executable open. An exclusive write-access check failed and Windows Restart Manager confirmed the holder. That process kept its original binary. The verified replacement is `target/release/lotuspulse-mcp.exe`, ready to copy after that session exits. No existing process was stopped.

The working tree uses portable home paths and generic workload examples. A configured offload target now requires an explicit hostname pin. Old configurations without that pin default to local. No offload configuration existed in the installed profile during this pass.

The current source, public proof and release binaries were checked for known private names, account and machine identifiers, workload signatures, machine-specific addresses and home paths. Credential-pattern checks emitted counts only. No private identifiers were found in the final files under those checks. The requested publisher identity, upstream copyright notices, public project links and dependency names are retained. The crate inventory covers 122 registry packages with 67 distinct notice texts.

**Publication remains blocked on history.** `git log -p` on the main ancestry found a private host alias and workload signature, including commits `1711aab` and `0d76807`. The earlier source also used a literal loopback address. An all-refs scan found copies in local snapshot refs. Removing these identifiers in the current tree leaves earlier revisions accessible. No history was rewritten, no remote was added, and nothing was published.
