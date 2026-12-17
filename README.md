# LotusPulse

A native Windows tray monitor that helps local agents take turns. Open it to see whether the machine has room for another build or model, who has reserved that room, and what was running when memory or temperature peaked.

![LotusPulse showing live hardware charts in dark mode](proof/panel-dark.png)

[Light appearance](proof/panel-light.png) · [Tray states](proof/tray-states.png) · [Measured CPU and memory use](proof/REPORT.md)

## Read the panel

Click the notification-area icon to open **Overview**. The headline gives the current condition. Five traces show the last three minutes of GPU temperature, GPU board power, CPU utility, system memory commit and dedicated VRAM. Each trace scales independently. Gaps indicate missing readings. The number at the right is the latest sample.

| Signal | How to read it |
| --- | --- |
| Calm or busy | A busy system has a reservation or elevated CPU or GPU utilization. Each new request still has to fit within all four admission limits. |
| Hot | The CPU or GPU has reached its configured temperature threshold. GPU power measures board power in watts. |
| Memory pressure | System commit, dedicated VRAM or available physical RAM crossed a limit. Commit measures memory Windows has promised relative to its backing limit. |
| Budget holds | **Details** lists the agent, reason, remaining minutes and requested VRAM, RAM and CPU. |
| Model signals | Ollama supplies loaded model names and reported VRAM. Process discovery associates Ollama runner PIDs with those models when available and lists standalone runtimes separately. Admission uses measured GPU VRAM. |
| Event replay | **Details** shows the latest recorded event, its peak time, readings and sampled workloads. `why_hot` also accepts a time to look up earlier events. |
| Keep awake | An active reservation or recent agent CPU activity can hold a Windows system power request. The app releases it after a 45-second idle grace period. |
| Advisors | **Details** groups recognized MCP processes by agent session, flags identical launches under one session, and totals working sets by server. Windows working sets can include shared pages. Bounded storage scans report lower bounds. |

Windows performance counters supply CPU and memory metrics. NVIDIA NVML supplies GPU metrics. On a supported AMD Ryzen installation, the optional CPU helper reads package temperature. With the sensor unavailable, the panel shows CPU utility, clock and power plan as a stress proxy. A missing reading appears as a dash.

## Install on Windows

Run `LotusPulse-Setup-<version>.exe` to install under `%LOCALAPPDATA%\Programs\LotusPulse`. Setup adds LotusPulse to Start and registers it in **Settings → Apps**. **Start at login** is selected by default. The optional **CPU temperature** task requires elevation and the separately installed AMD SDK.

Open **LotusPulse** from Start or click its notification-area icon. Opening it again focuses the existing panel and posts a notification. Close the panel to return to the tray. To exit, right-click the tray icon and select **Quit** or run `lotuspulse.exe --quit`. The Start shortcut uses `--show`.

Uninstall from **Settings → Apps**. The uninstall dialog offers to remove app data and, when present, the CPU temperature task. The data checkbox is initially clear. Setup requests a clean tray exit during upgrades and starts the new tray after copying the files. Exit MCP clients that have the installed server executable open before upgrading or uninstalling.

## Build from source

Use Windows x64, stable Rust with the MSVC toolchain, and Visual C++ Build Tools. For CPU temperature support, build in an x64 Visual Studio developer shell with the AMD Ryzen Master **Monitoring SDK 3.1.1.5478** headers. The build detects the default SDK include directory, or accepts its location in `RYZEN_MONITORING_INCLUDE`. The baseline build requires only Rust and the Microsoft toolchain.

```powershell
cargo test --workspace --locked
cargo build --workspace --release --locked -j 4
```

To build the installer, use Inno Setup 6.7 or newer and make the AMD SDK headers available to the x64 developer shell. Run `./scripts/build-installer.ps1` to build and package into `dist/`. The script accepts `-Iscc` and checks `tools/InnoSetup/ISCC.exe` and PATH by default. Setup ships the LotusPulse helper and its scripts. Install the AMD SDK separately.

## AMD CPU temperature

The optional `lotuspulse-cputemp.exe` helper reads the AMD Ryzen Master Monitoring SDK every two seconds and atomically publishes `%ProgramData%\LotusPulse\cpu_temp.json`. The helper creates the shared directory with a protected ACL that grants SYSTEM and Administrators full control and Users read and execute access. It refuses to use an existing directory with different permissions or a reparse point. The unelevated tray and MCP accept readings less than ten seconds old and fall back to the legacy LocalAppData sample, then CPU utility and clock.

Install the SDK separately. After building, run the following from the checkout in an elevated 64-bit PowerShell as the same Windows user who runs the tray. The script makes the SDK driver available, installs the helper under Program Files and starts the highest-privilege logon task. The SDK license covers internal evaluation and sets conditions on object-code distribution.

```powershell
& ./scripts/install-cputemp-task.ps1
# Remove the helper, task, and shared temperature sample.
& ./scripts/uninstall-cputemp-task.ps1
```

## Settings and history

**Settings** changes the appearance, closed-panel sample interval, CPU and GPU heat thresholds, commit and VRAM limits, and per-user login startup. **Settings → Appearance** switches skins and color modes immediately. Lotus in Ink follows Windows by default. Windows contrast themes supply system colors to every skin. The CPU heat threshold starts at 90 °C. The tray samples once per second while open and every four seconds while closed by default. **Notifications** toggles heat, memory pressure, low disk space, refused claims and optional slot-grant notifications. Clicking a notification opens **Details**.

The tray and server use `%LOCALAPPDATA%\LotusPulse`. Both accept `--data-directory PATH` for isolated use. Local files include `config.json`, `latest.json`, reservations under `slots/`, rotating event history in `heatlog.jsonl`, and minute summaries under `minutes/`. History can contain local model, process and folder names. The panel shortcuts are **1** for Overview, **2** for Details, **3** for Connect, and **S** for Settings when the panel has keyboard focus.

Additional settings in `config.json` include minimum available RAM, maximum CPU utility, the low-disk threshold, rearm margin and cooldown. Start a new tray session after editing this file by hand. Settings writes CPU heat thresholds to `cpu-heat.json` and the optional `skin` and `mode` values to `appearance.json`. The shared `config.json` keeps the legacy `theme` key so older MCP clients can still read it. The default low-disk warning fires below 10 GiB, rearms at 12 GiB and has a one-hour cooldown.

After installing, point each client's LotusPulse registration at the packaged server and reconnect the client. Clients using this path launch the MCP binary shipped with the tray.

## Use with agents

Register `%LOCALAPPDATA%\Programs\LotusPulse\lotuspulse-mcp.exe` in each client that should coordinate workloads. In these examples, `~` represents the Windows user profile and local app data uses its default location. Use the actual absolute executable path in the client configuration. Existing standalone binaries in `~/.local/bin` can stay in place during migration.

**Codex** · `~/.codex/config.toml`

```toml
[mcp_servers.lotuspulse]
command = "~/AppData/Local/Programs/LotusPulse/lotuspulse-mcp.exe"
args = []
```

**T3 MCP registry** · `t3_mcp_server_update` arguments

```json
{
  "name": "lotuspulse",
  "server": {
    "command": "~/AppData/Local/Programs/LotusPulse/lotuspulse-mcp.exe",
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
        "command": ["~/AppData/Local/Programs/LotusPulse/lotuspulse-mcp.exe"]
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
      "command": "~/AppData/Local/Programs/LotusPulse/lotuspulse-mcp.exe",
      "args": []
    }
  }
}
```

A typical agent calls `lotus_status` first, then `claim_slot` before a heavy build or GPU model job. A busy result identifies shortages and active holders. An admitted agent releases its `hold_id` with `release_slot` when finished. An agent whose model stays loaded past its hold renews it with `renew_slot` before it expires: a fresh claim would count the loaded model twice and be refused.

| Tool | Purpose |
| --- | --- |
| `lotus_status` / `mac_status` | Read sensors, sample age, models, reservations and keep-awake state. |
| `claim_slot` | Request a weighted `heavy_build` or `gpu_model` reservation. An optional `request_id` is echoed in the reply and in the tray's refusal notice. |
| `renew_slot` | Extend a live hold by `hold_id` without a new admission check. |
| `release_slot` / `slot_status` | Release a specific hold or inspect current holds and limits. |
| `why_hot` | Replay the latest heat or memory event, or the one nearest a local time, ISO timestamp or Unix time. |
| `check_offload` | Check a configured CPU host for an eligible, portable job. Offload defaults to disabled. |

Default admission limits are 90% VRAM, 90% commit, at least 4 GiB free RAM and 85% CPU. Admission adds current use, existing holds and the new budget. A default GPU claim asks for 2 GiB VRAM, 1 GiB RAM and 10% CPU. A default build asks for 2 GiB RAM and 25% CPU. Set explicit weights with `vram_gb`, `ram_gb` and `cpu_pct`. Omitted weights become zero when any weight is supplied. Holds default to 60 minutes and can be associated with a process ID.

Optional offload requires a locally configured `offload` object with `name`, `sshHost` and `approvedHost`. The bare hostname must match the explicit approval. Earlier configurations need that field before probing resumes. Only declared portable CPU work is eligible. The server reads remote load and memory using batch SSH with an existing trusted host key. It returns a local decision on errors. While the tray is running, the server reads samples younger than ten seconds and asks the client to retry when a fresh sample is unavailable. It samples directly after the tray exits. Keep-awake and recording require the tray.

## Pulse Fleet (optional)

The Fleet tab shows this machine and the peers listed in `fleet.json`, in file order. While visible, it reads their [Pulse Fleet v1](https://github.com/blurxy/omarchypulse/blob/main/docs/fleet-protocol.md) summaries every 30 seconds. A peer that fails its identity check, times out or returns an invalid summary shows **Not reachable**.

To read a peer, set its `name`, `node_id`, `address` (`<PEER_TAILSCALE_IP>:47735`) and `outbound_token` in the private file below. Use the matching inbound token from that peer. Reading peers does not require a local listener. To let peers read this machine, configure the optional server as follows.

- It shares only coarse readings: temperatures, CPU busy, free RAM and VRAM, disk %, and slot counts. It never shares process names, paths, users or window titles.
- It binds only to this machine's Tailscale address. It accepts requests only when they carry a per-peer bearer token and come from that peer's Tailscale identity, checked with WhoIs.

To turn it on:

1. Create `%LOCALAPPDATA%\LotusPulse\fleet.json`, readable only by your account:

```json
{
  "bind": "<THIS_MACHINE_TAILSCALE_IPV4>:47735",
  "peers": [
    { "name": "laptop", "node_id": "<PEER_STABLE_ID>", "inbound_token": "<64_HEX_TOKEN>" }
  ]
}
```

2. On the peer, set the matching `outbound_token` and this machine's address.
3. Allow inbound TCP on that port, on the Tailscale adapter only (admin PowerShell):

```powershell
New-NetFirewallRule -DisplayName 'LotusPulse Fleet v1' -Direction Inbound -Action Allow -Protocol TCP -LocalPort 47735 -InterfaceAlias 'Tailscale' -RemoteAddress 100.64.0.0/10,fd7a:115c:a1e0::/48 -Program "$env:LOCALAPPDATA\Programs\LotusPulse\lotuspulse.exe" -Profile Any
```

4. Make sure your tailnet policy lets the peer reach this machine on that port.
5. Restart LotusPulse. If Fleet doesn't start, read `fleet-error.json` in the same folder.

## Credits

- Lotus in Ink designed by GPT-6.2 Astra
- Fluent Sovereign designed by Gemini 4 Hydrogen
- Phosphor Ledger designed by Kimi K3.1 Pro
- Needle & Lamp designed by Claude Fable 5.2

Concept images for all four skins were rendered with GPT-6.2 Astra's image model.

## License

Copyright © 2026 blurxy. LotusPulse is available under the [PolyForm Strict License 1.0.0](LICENSE.md). Dependencies retain their own terms. [Third-party notices](THIRD_PARTY_NOTICES.md)
