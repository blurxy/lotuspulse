# LotusPulse

A native Windows tray monitor that helps local agents take turns. Open it to see whether the machine has room for another build or model, who has reserved that room, and what was running when memory or temperature peaked.

![LotusPulse showing live hardware charts in dark mode](proof/panel-dark.png)

[Light appearance](proof/panel-light.png) · [Tray states](proof/tray-states.png) · [Measured CPU and memory use](proof/REPORT.md)

## Read the panel

Click the notification-area icon to open **Overview**. The headline gives the current condition. Five traces show the last three minutes of GPU temperature, GPU board power, CPU utility, system memory commit and dedicated VRAM. Each trace scales independently. Gaps indicate missing readings. The number at the right is the latest sample.

| Signal | How to read it |
| --- | --- |
| Calm or busy | A busy system has a reservation or elevated CPU or GPU utilization. Each new request still has to fit within all four admission limits. |
| Hot | The GPU has reached its configured temperature threshold. GPU power measures board power in watts. |
| Memory pressure | System commit, dedicated VRAM or available physical RAM crossed a limit. Commit measures memory Windows has promised relative to its backing limit. |
| Budget holds | **Details** lists the agent, reason, remaining minutes and requested VRAM, RAM and CPU. |
| Model signals | Ollama supplies loaded model names and reported VRAM. Process discovery can independently identify the backing runtime. These figures can overlap. |
| Event replay | **Details** shows the latest recorded event, its peak time, readings and sampled workloads. `why_hot` also accepts a time to look up earlier events. |
| Keep awake | An active reservation or recent agent CPU activity can hold a Windows system power request. The app releases it after a 45-second idle grace period. |
| Advisors | **Details** groups duplicate MCP children and estimates large folders. Bounded storage scans report lower bounds. |

Windows performance counters supply CPU and memory metrics. NVIDIA NVML supplies GPU metrics. On a supported AMD Ryzen installation, the optional monitoring provider reads package temperature. With the sensor unavailable, the panel shows CPU utility, clock and power plan as a stress proxy. A missing reading appears as a dash.

## Build and run

Use Windows x64, stable Rust with the MSVC toolchain, and Visual C++ Build Tools. For CPU temperature support, build in an x64 Visual Studio developer shell with the AMD Ryzen Master **Monitoring SDK 3.1** headers. The build detects the default SDK include directory, or accepts its location in `RYZEN_MONITORING_INCLUDE`. The baseline build requires only Rust and the Microsoft toolchain.

```powershell
cargo test --workspace --locked
cargo build --workspace --release --locked
$bin = Join-Path ~ '.local/bin'
New-Item -ItemType Directory -Path $bin -Force | Out-Null
Copy-Item ./target/release/lotuspulse.exe, ./target/release/lotuspulse-mcp.exe -Destination $bin
& (Join-Path $bin 'lotuspulse.exe')
```

Close the panel to return to the tray. Right-click the icon and select **Quit** to stop the sampler. Existing MCP clients can hold their server executable open during upgrades.

## Settings and history

**Settings** changes the appearance, closed-panel sample interval, GPU heat threshold, commit and VRAM limits, and per-user login startup. Windows appearance is the default. The tray samples once per second while open and every four seconds while closed by default. Start at login points to the installed tray executable under `~/.local/bin`.

The tray and server use `%LOCALAPPDATA%\LotusPulse`. Both accept `--data-directory PATH` for isolated use. Local files include `config.json`, `latest.json`, reservations under `slots/`, rotating event history in `heatlog.jsonl`, and minute summaries under `minutes/`. History can contain local model, process and folder names. The panel shortcuts are **1** for Overview, **2** for Details, and **S** for Settings when the panel has keyboard focus.

Additional settings in `config.json` include minimum available RAM, maximum CPU utility, the low-disk threshold, rearm margin and cooldown. Start a new tray session after editing this file by hand. The default low-disk warning fires below 10 GiB, rearms at 12 GiB and has a one-hour cooldown.

## Use with agents

Register the stdio executable in each client that should coordinate workloads. In these examples, `~` represents the Windows user profile. Expand it to an absolute path before saving a client configuration that launches executables directly.

**Codex** · `~/.codex/config.toml`

```toml
[mcp_servers.lotuspulse]
command = "~/.local/bin/lotuspulse-mcp.exe"
args = []
```

**T3 MCP registry** · `t3_mcp_server_update` arguments

```json
{
  "name": "lotuspulse",
  "server": {
    "command": "~/.local/bin/lotuspulse-mcp.exe",
    "args": [],
    "enabled": true
  }
}
```

**OpenCode 2** · `~/.config/opencode/opencode.json`

```json
{
  "mcp": {
    "servers": {
      "lotuspulse": {
        "type": "local",
        "command": ["~/.local/bin/lotuspulse-mcp.exe"]
      }
    }
  }
}
```

**Antigravity** · Use the client's **View raw config** path. One supported location is `~/.gemini/config/mcp_config.json`. If the installed client opens `~/.gemini/antigravity/mcp_config.json`, use the same entry there.

```json
{
  "mcpServers": {
    "lotuspulse": {
      "command": "~/.local/bin/lotuspulse-mcp.exe",
      "args": []
    }
  }
}
```

A typical agent calls `lotus_status` first, then `claim_slot` before a heavy build or GPU model job. A busy result identifies shortages and active holders. An admitted agent releases its `hold_id` with `release_slot` when finished.

| Tool | Purpose |
| --- | --- |
| `lotus_status` / `mac_status` | Read sensors, sample age, models, reservations and keep-awake state. |
| `claim_slot` | Request a weighted `heavy_build` or `gpu_model` reservation. |
| `release_slot` / `slot_status` | Release a specific hold or inspect current holds and limits. |
| `why_hot` | Replay the latest heat or memory event, or the one nearest a local time, ISO timestamp or Unix time. |
| `check_offload` | Check a configured CPU host for an eligible, portable job. Offload defaults to disabled. |

Default admission limits are 90% VRAM, 90% commit, at least 4 GiB free RAM and 85% CPU. Admission adds current use, existing holds and the new budget. A default GPU claim asks for 2 GiB VRAM, 1 GiB RAM and 10% CPU. A default build asks for 2 GiB RAM and 25% CPU. Set explicit weights with `vram_gb`, `ram_gb` and `cpu_pct`. Omitted weights become zero when any weight is supplied. Holds default to 60 minutes and can be associated with a process ID.

Optional offload requires a locally configured `offload` object with `name`, `sshHost` and `approvedHost`. The bare hostname must match the explicit approval. Earlier configurations need that field before probing resumes. Only declared portable CPU work is eligible. The server reads remote load and memory using batch SSH with an existing trusted host key. It returns a local decision on errors. The server can sample directly with the tray closed. Keep-awake and recording require the tray.

## License

Copyright © 2026 blurxy. LotusPulse is available under the [PolyForm Strict License 1.0.0](LICENSE.md). Dependencies retain their own terms. [Third-party notices](THIRD_PARTY_NOTICES.md)
