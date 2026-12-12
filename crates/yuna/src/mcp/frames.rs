//! The `frames` tool
//! ([ADR-0155](../../../../docs/adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)):
//! an output's frames after the agent's cursor, from its seat's record (`frame_record.rs`), with
//! the inputs and commits of the seat they cover, and when each was presented.
//!
//! It never waits: a frame comes at its output's refresh, which on a manual clock comes only once
//! `clock advance` passes it, and on the real clock within a period, so an agent reads again after
//! its next action or advance.

use serde_json::{Map, Value};
use yuna_types::OutputId;

use super::Server;
use super::tools::{self, FramesCall, MAX_FRAMES_PER_REPLY, MAX_RECORDS_PER_REPLY, ToolResult};
use crate::PageLimits;

impl Server {
    pub(super) fn frames(&mut self, arguments: Map<String, Value>) -> ToolResult {
        let call: FramesCall = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return ToolResult::failed(reason),
        };
        let seat = match self.agent_seat(call.seat) {
            Ok(seat) => seat,
            Err(failed) => return failed,
        };
        let limits = PageLimits {
            frames: MAX_FRAMES_PER_REPLY,
            records: MAX_RECORDS_PER_REPLY,
        };
        let output = OutputId(call.output);
        // Without a cursor, a cursor past every frame: no past frame, and `next` the newest.
        let after = call.after.unwrap_or(u64::MAX);
        let page = match self.compositor.frames(seat, output, after, limits) {
            Ok(page) => page,
            Err(error) => return ToolResult::failed(error.to_string()),
        };
        if let Some(after) = call.after
            && after > page.next
        {
            return ToolResult::failed(format!(
                "after {after} is past output {}'s newest frame, {}: give a reply's next, from \
                 this output",
                output.0, page.next
            ));
        }
        let program_of = |number: u64| self.client_programs.get(&number).copied();
        ToolResult::done(tools::frames_json(&page, &program_of))
    }
}
