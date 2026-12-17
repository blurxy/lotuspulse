use lotuspulse_core::{
    Config, Result as CoreResult, data_directory, history, monitor::Snapshot, offload, slots,
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ServerCapabilities, ServerInfo},
    schemars::{self, JsonSchema},
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

#[derive(Clone)]
struct LotusPulse {
    data: PathBuf,
}

#[derive(Deserialize, JsonSchema)]
struct ClaimArgs {
    #[schemars(with = "ClaimKindSchema")]
    kind: slots::Kind,
    reason: String,
    minutes: Option<u64>,
    pid: Option<u32>,
    agent: Option<String>,
    vram_gb: Option<f64>,
    ram_gb: Option<f64>,
    cpu_pct: Option<f64>,
    /// Optional ID of your choice, echoed in the reply and in the tray's refusal notice.
    request_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct RenewArgs {
    hold_id: String,
    /// New lifetime from now, in minutes (default 60, at most 240).
    minutes: Option<u64>,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
enum ClaimKindSchema {
    GpuModel,
    HeavyBuild,
}

#[derive(Deserialize, JsonSchema)]
struct ReleaseArgs {
    hold_id: String,
}

#[derive(Deserialize, JsonSchema)]
struct EventArgs {
    /// Local HH:mm, local YYYY-MM-DD HH:mm:ss, ISO 8601 with offset, or Unix seconds as text.
    at: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct OffloadArgs {
    #[schemars(with = "JobSchema")]
    kind: offload::Job,
    /// Confirm the workload is a light, portable CPU job.
    portable: bool,
    /// True for any trading inputs or outputs.
    trading_data: bool,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
enum JobSchema {
    Ffmpeg,
    Node,
    Python,
    GpuModel,
    HeavyBuild,
    Other,
}

fn response(value: CoreResult<impl Serialize>) -> std::result::Result<CallToolResult, ErrorData> {
    match value {
        Ok(value) => Ok(CallToolResult::structured(
            serde_json::to_value(value)
                .map_err(|err| ErrorData::internal_error(err.to_string(), None))?,
        )),
        Err(err) => Ok(CallToolResult::error(vec![rmcp::model::Content::text(
            err.to_string(),
        )])),
    }
}

#[tool_router]
impl LotusPulse {
    fn new(data: PathBuf) -> Self {
        Self { data }
    }

    #[tool(
        description = "Show live sensor readings, sample age, models, resource holds, disk and keep-awake state."
    )]
    async fn lotus_status(&self) -> std::result::Result<CallToolResult, ErrorData> {
        let data = self.data.clone();
        response(blocking(move || Snapshot::status(&data)).await)
    }

    #[tool(description = "Compatibility alias for lotus_status.")]
    async fn mac_status(&self) -> std::result::Result<CallToolResult, ErrorData> {
        self.lotus_status().await
    }

    #[tool(
        description = "Get the latest recorded heat or memory/VRAM pressure event, or the event nearest at. Includes peak readings, nearby top processes, models and observed holds."
    )]
    async fn why_hot(
        &self,
        Parameters(args): Parameters<EventArgs>,
    ) -> std::result::Result<CallToolResult, ErrorData> {
        let data = self.data.clone();
        let value = blocking(move || {
            let live = Snapshot::cached(&data)?.map_or_else(Vec::new, |s| s.active_events);
            Ok(json!({ "event": history::nearest(&data, live, args.at.as_deref())? }))
        })
        .await;
        response(value)
    }

    #[tool(
        description = "Reserve projected CPU%, RAM GiB and VRAM GiB for a local heavy build or GPU model. Returns shortages and current holders when busy."
    )]
    async fn claim_slot(
        &self,
        Parameters(args): Parameters<ClaimArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResult, ErrorData> {
        let data = self.data.clone();
        let request = slots::Request {
            kind: args.kind,
            reason: args.reason,
            minutes: args.minutes.unwrap_or(60),
            pid: args.pid,
            agent: args.agent.unwrap_or_else(|| {
                ctx.peer
                    .peer_info()
                    .map_or_else(|| "MCP client".into(), |peer| peer.client_info.name.clone())
            }),
            budget: slots::Budget::for_request(args.kind, args.vram_gb, args.ram_gb, args.cpu_pct),
            request_id: args.request_id,
        };
        let value = blocking(move || {
            let config = Config::read(&data)?;
            let reading = Snapshot::for_admission(&data)?;
            slots::Store::new(&data)?.claim(config.limits, &reading, request)
        })
        .await;
        response(value)
    }

    #[tool(description = "Release a reservation using the opaque hold_id returned by claim_slot.")]
    async fn release_slot(
        &self,
        Parameters(args): Parameters<ReleaseArgs>,
    ) -> std::result::Result<CallToolResult, ErrorData> {
        response(
            slots::Store::new(&self.data)
                .and_then(|store| Ok(json!({ "released": store.release(&args.hold_id)? }))),
        )
    }

    #[tool(
        description = "Extend a live reservation by hold_id before it expires, without a new admission check, so a loaded model is not counted twice. Returns renewed: false when the hold has expired or is unknown; then claim again."
    )]
    async fn renew_slot(
        &self,
        Parameters(args): Parameters<RenewArgs>,
    ) -> std::result::Result<CallToolResult, ErrorData> {
        response(slots::Store::new(&self.data).and_then(|store| {
            let hold = store.renew(&args.hold_id, args.minutes.unwrap_or(60))?;
            Ok(json!({ "renewed": hold.is_some(), "hold": hold }))
        }))
    }

    #[tool(description = "List current resource holds and configured headroom limits.")]
    async fn slot_status(&self) -> std::result::Result<CallToolResult, ErrorData> {
        response((|| {
            Ok(json!({
                "holders": slots::Store::new(&self.data)?.status()?,
                "limits": Config::read(&self.data)?.limits,
            }))
        })())
    }

    #[tool(
        description = "Check current batch SSH, RAM and 1-minute load on the approved CPU host. The check is advisory and defaults to local."
    )]
    async fn check_offload(
        &self,
        Parameters(args): Parameters<OffloadArgs>,
    ) -> std::result::Result<CallToolResult, ErrorData> {
        let data = self.data.clone();
        response(
            blocking(move || {
                let config = Config::read(&data)?;
                Ok(offload::check(
                    config.offload.as_ref(),
                    args.kind,
                    args.portable,
                    args.trading_data,
                ))
            })
            .await,
        )
    }
}

#[tool_handler]
impl ServerHandler for LotusPulse {
    fn get_info(&self) -> ServerInfo {
        let mut info = ServerInfo::default();
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.server_info.name = "lotuspulse".into();
        info.server_info.version = env!("CARGO_PKG_VERSION").into();
        info
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CoreResult<T> + Send + 'static,
) -> CoreResult<T> {
    tokio::task::spawn_blocking(work).await?
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> CoreResult<()> {
    let service = LotusPulse::new(data_directory()?).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
