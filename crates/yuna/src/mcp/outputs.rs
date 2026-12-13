//! The `outputs` and `workspaces` tools: a seat's virtual outputs listed, created, configured and
//! removed ([ADR-0049](../../../../docs/adr/0049-vrr-and-hdr-outputs-through-mcp.md),
//! [ADR-0090](../../../../docs/adr/0090-an-outputs-mode-and-scale-changed-whole-through-mcp.md)),
//! and its workspaces listed, created, removed, shown, and given a window.
//!
//! Both act through `yuna-ipc`'s commands, whose dispatch checks the seat of what they name and
//! the bounds on what an agent's seat asks: an output's side, all outputs' pixels together, the
//! name of every workspace a command names
//! ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md));
//! a refusal's text is the call's failure. `seat create`'s first output (`seats.rs`) is read and
//! bounded here with the dispatch's own functions. Its neighbours: `mod.rs` holds the server;
//! `tools/` the tools' schemas, arguments and results.

use serde_json::{Map, Value, json};
use yuna_ipc::{Caller, Command, Done, OutputSettings};
use yuna_types::{OutputId, SeatId, WindowId};

use super::Server;
use super::tools::{self, OutputsCall, ToolResult, WorkspacesCall};
use crate::command::{agent_output_fits, new_output_mode};
use crate::output::OutputMode;

impl Server {
    /// An output mode from a call's values, each defaulting to the default output's
    /// ([`Command::AddOutput`]'s reading): `seat create`'s first output.
    pub(super) fn mode_of(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        rate: Option<f64>,
        scale: Option<f64>,
        vrr_min: Option<f64>,
        hdr: Option<bool>,
    ) -> Result<OutputMode, ToolResult> {
        let settings = output_settings(width, height, rate, scale, vrr_min, hdr);
        new_output_mode(settings, self.compositor.default_output())
            .map_err(|refused| ToolResult::failed(refused.to_string()))
    }

    /// Refuses `mode` for an agent's new output, `seat create`'s first, as the dispatch refuses
    /// an output an agent's seat adds: checked before anything is made.
    pub(super) fn check_output_size(&self, mode: &OutputMode) -> Result<(), ToolResult> {
        let others = self
            .compositor
            .output_descriptions()
            .into_iter()
            .map(|output| (output.mode.width(), output.mode.height()));
        agent_output_fits((mode.width(), mode.height()), others, None)
            .map_err(|refused| ToolResult::failed(refused.to_string()))
    }

    /// The output `output` of `seat`, described; none for an unknown one or another seat's.
    fn output_of(&self, seat: SeatId, output: OutputId) -> Option<Value> {
        self.compositor
            .output_descriptions()
            .iter()
            .find(|description| description.id == output && description.seat == seat)
            .map(tools::output_json)
    }

    pub(super) fn outputs(&mut self, arguments: Map<String, Value>) -> ToolResult {
        let call = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return ToolResult::failed(reason),
        };
        let seat = match &call {
            OutputsCall::List { seat }
            | OutputsCall::Create { seat, .. }
            | OutputsCall::Configure { seat, .. }
            | OutputsCall::Remove { seat, .. } => *seat,
        };
        let seat = match self.agent_seat(seat) {
            Ok(seat) => seat,
            Err(failed) => return failed,
        };
        let caller = Caller::on_seat(seat);
        // The dispatch refuses another seat's output, in MCP's words.
        match call {
            OutputsCall::List { .. } => {
                let outputs: Vec<Value> = self
                    .compositor
                    .output_descriptions()
                    .iter()
                    .filter(|output| output.seat == seat)
                    .map(tools::output_json)
                    .collect();
                ToolResult::done(json!({ "outputs": outputs }))
            }
            OutputsCall::Create {
                width,
                height,
                rate,
                scale,
                vrr_min,
                hdr,
                ..
            } => {
                let settings = output_settings(width, height, rate, scale, vrr_min, hdr);
                match self
                    .compositor
                    .command(caller, Command::AddOutput(settings))
                {
                    Ok(done) => {
                        // `AddOutput` answers with the output it added.
                        let added = match done {
                            Done::OutputAdded(id) => self.output_of(seat, id),
                            _ => None,
                        };
                        ToolResult::done(json!({ "output": added }))
                    }
                    Err(refused) => ToolResult::failed(refused.to_string()),
                }
            }
            OutputsCall::Configure {
                output,
                width,
                height,
                rate,
                scale,
                vrr_min,
                hdr,
                ..
            } => {
                let output = OutputId(output);
                let settings = output_settings(width, height, rate, scale, vrr_min, hdr);
                match self
                    .compositor
                    .command(caller, Command::ConfigureOutput { output, settings })
                {
                    Ok(_) => ToolResult::done(json!({ "output": self.output_of(seat, output) })),
                    Err(refused) => ToolResult::failed(refused.to_string()),
                }
            }
            OutputsCall::Remove { output, .. } => {
                match self
                    .compositor
                    .command(caller, Command::RemoveOutput(OutputId(output)))
                {
                    Ok(_) => ToolResult::done(json!({ "removed": output })),
                    Err(refused) => ToolResult::failed(refused.to_string()),
                }
            }
        }
    }

    pub(super) fn workspaces(&mut self, arguments: Map<String, Value>) -> ToolResult {
        let call: WorkspacesCall = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return ToolResult::failed(reason),
        };
        let seat = match &call {
            WorkspacesCall::List { seat }
            | WorkspacesCall::Create { seat, .. }
            | WorkspacesCall::Remove { seat, .. }
            | WorkspacesCall::Focus { seat, .. }
            | WorkspacesCall::MoveWindow { seat, .. } => *seat,
        };
        let seat = match self.agent_seat(seat) {
            Ok(seat) => seat,
            Err(failed) => return failed,
        };
        let caller = Caller::on_seat(seat);
        let changed = match call {
            WorkspacesCall::List { .. } => Ok(Done::Applied),
            // The dispatch refuses a name past the bound on an agent's, and another seat's output
            // or window, in MCP's words.
            WorkspacesCall::Create { name, output, .. } => self.compositor.command(
                caller,
                Command::AddWorkspace {
                    name,
                    output: output.map(OutputId),
                },
            ),
            WorkspacesCall::Remove { name, .. } => self
                .compositor
                .command(caller, Command::RemoveWorkspace(name)),
            WorkspacesCall::Focus { name, .. } => self
                .compositor
                .command(caller, Command::FocusWorkspace(name)),
            WorkspacesCall::MoveWindow {
                window, workspace, ..
            } => self.compositor.command(
                caller,
                Command::MoveWindowToWorkspace {
                    window: Some(WindowId(window)),
                    workspace,
                },
            ),
        };
        if let Err(error) = changed {
            return ToolResult::failed(error.to_string());
        }
        let outputs: Vec<Value> = self
            .compositor
            .output_descriptions()
            .iter()
            .filter(|output| output.seat == seat)
            .map(|output| {
                let workspaces: Vec<Value> = self
                    .compositor
                    .layout()
                    .workspaces(output.id)
                    .unwrap_or_default()
                    .iter()
                    .map(tools::workspace_json)
                    .collect();
                json!({ "output": output.id.0, "workspaces": workspaces })
            })
            .collect();
        ToolResult::done(json!({ "outputs": outputs }))
    }
}

/// A command's output settings from a call's values.
fn output_settings(
    width: Option<u32>,
    height: Option<u32>,
    rate: Option<f64>,
    scale: Option<f64>,
    vrr_min: Option<f64>,
    hdr: Option<bool>,
) -> OutputSettings {
    let mut settings = OutputSettings::default();
    settings.width = width;
    settings.height = height;
    settings.rate = rate;
    settings.scale = scale;
    settings.vrr_min = vrr_min;
    settings.hdr = hdr;
    settings
}
