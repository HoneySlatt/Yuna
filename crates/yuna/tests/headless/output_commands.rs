//! The output commands of `yuna-ipc` through `Compositor::command`, as MCP's `outputs` gives
//! them, the bounds on what an agent's seat asks, checked in the one dispatch for whoever asks
//! for that seat, and the dispatch's first check, that the caller's seat exists
//! ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
//! What an output's change does to its clients and windows is `outputs.rs`'s.

use yuna::colour::description::PG32UCDM;
use yuna::mcp::{MAX_OUTPUT_PIXELS, MAX_OUTPUT_SIDE, MAX_WORKSPACE_NAME};
use yuna::{Compositor, MAX_OUTPUTS, OWNER_SEAT, OutputDescription, OutputMode};
use yuna_ipc::{Caller, Command, Done, Event, OutputSettings, Refusal};
use yuna_types::{Direction, OutputId, SeatId, WindowId};

use crate::client::Client;
use crate::{OUTPUT, RED, manual_compositor, open_and_commit, owner, run_armed_deadlines};

/// Settings of `width` × `height` pixels, the other values left out.
fn sized(width: u32, height: u32) -> OutputSettings {
    let mut settings = OutputSettings::default();
    settings.width = Some(width);
    settings.height = Some(height);
    settings
}

/// Adds an output of `settings` for `caller`, and gives its id.
fn add(compositor: &mut Compositor, caller: Caller, settings: OutputSettings) -> OutputId {
    match compositor.command(caller, Command::AddOutput(settings)) {
        Ok(Done::OutputAdded(id)) => id,
        other => panic!("no output added: {other:?}"),
    }
}

/// Output `id`, described.
fn described(compositor: &Compositor, id: OutputId) -> OutputDescription {
    compositor
        .output_descriptions()
        .into_iter()
        .find(|output| output.id == id)
        .expect("the output")
}

/// An agent's seat with its first output, as MCP's `seat create` makes it, everything drawn.
fn agents_seat(compositor: &mut Compositor) -> (Caller, OutputId) {
    let seat = compositor.add_seat().expect("an agent's seat");
    let caller = Caller::on_seat(seat);
    let first = add(compositor, caller, sized(1920, 1080));
    run_armed_deadlines(compositor);
    (caller, first)
}

/// Asserts that `command` is refused for `caller` as `refused`, and that nothing changed: the
/// outputs are as they were, no refresh is armed and no event is built.
fn assert_refused(compositor: &mut Compositor, caller: Caller, command: Command, refused: Refusal) {
    let outputs = compositor.output_descriptions();
    assert_eq!(
        compositor.command(caller, command.clone()),
        Err(refused),
        "{command:?}"
    );
    assert_eq!(compositor.output_descriptions(), outputs, "{command:?}");
    assert_eq!(
        compositor.next_deadline(),
        None,
        "{command:?} armed a refresh"
    );
    assert_eq!(compositor.take_events(), Vec::<Event>::new(), "{command:?}");
}

/// A scale that is not a whole number of 120ths is taken at the nearest one, which clients hear
/// (`wp_fractional_scale_v1`), and the output reports the scale taken: 1.33 is 160/120
/// (ADR-0187). The usual scales are exact.
#[test]
fn a_scale_asked_is_taken_at_its_nearest_120th_and_reported_so() {
    let mut compositor = manual_compositor();
    let (agent, first) = agents_seat(&mut compositor);
    let mut settings = sized(1920, 1080);
    settings.scale = Some(1.33);
    let output = add(&mut compositor, agent, settings);
    let taken = described(&compositor, output).mode.scale();
    assert_eq!(taken.in_120ths(), 160);
    assert_eq!(taken.get(), 160.0 / 120.0);

    let mut exact = OutputSettings::default();
    exact.scale = Some(1.25);
    assert_eq!(
        compositor.command(
            agent,
            Command::ConfigureOutput {
                output: first,
                settings: exact,
            },
        ),
        Ok(Done::Applied)
    );
    assert_eq!(described(&compositor, first).mode.scale().get(), 1.25);
}

/// An agent's seat adds an output, answered with its id, with the values it gives and the
/// default output's for the others; gives it another rate alone, which keeps its size, its
/// scale, its VRR range and its HDR; is refused a side past the agent's bound, nothing changed;
/// and removes it. Its last output, an output Yuna does not hold and the owner's are refused,
/// each changing nothing and arming nothing.
#[test]
fn an_agents_seat_adds_configures_and_removes_its_outputs_by_commands() {
    let mut compositor = manual_compositor();
    compositor.watch_events();
    let (agent, first) = agents_seat(&mut compositor);
    assert_eq!(described(&compositor, first).seat, agent.seat);
    let mut settings = sized(2560, 1440);
    settings.rate = Some(144.0);
    settings.scale = Some(1.25);
    settings.vrr_min = Some(48.0);
    settings.hdr = Some(true);
    let second = add(&mut compositor, agent, settings);
    let asked = OutputMode::new(2560, 1440, 144.0, 1.25)
        .and_then(|mode| mode.with_vrr(48.0))
        .expect("a mode")
        .with_hdr(PG32UCDM);
    assert_eq!(described(&compositor, second).mode, asked);
    let defaults = add(&mut compositor, agent, OutputSettings::default());
    assert_eq!(described(&compositor, defaults).mode, OutputMode::default());

    let mut rate_alone = OutputSettings::default();
    rate_alone.rate = Some(120.0);
    assert_eq!(
        compositor.command(
            agent,
            Command::ConfigureOutput {
                output: second,
                settings: rate_alone,
            },
        ),
        Ok(Done::Applied)
    );
    let retimed = described(&compositor, second).mode;
    assert_eq!(
        (
            retimed.width(),
            retimed.height(),
            retimed.rate(),
            retimed.scale().get(),
            retimed.vrr_min(),
            retimed.hdr(),
        ),
        (2560, 1440, 120.0, 1.25, Some(48.0), Some(PG32UCDM))
    );
    run_armed_deadlines(&mut compositor);
    compositor.take_events();

    let mut wide = OutputSettings::default();
    wide.width = Some(MAX_OUTPUT_SIDE + 1);
    assert_refused(
        &mut compositor,
        agent,
        Command::ConfigureOutput {
            output: second,
            settings: wide,
        },
        Refusal::OutputSidePastBound {
            width: MAX_OUTPUT_SIDE + 1,
            height: 1440,
            most: MAX_OUTPUT_SIDE,
        },
    );
    assert_refused(
        &mut compositor,
        agent,
        Command::AddOutput(sized(1, MAX_OUTPUT_SIDE + 1)),
        Refusal::OutputSidePastBound {
            width: 1,
            height: MAX_OUTPUT_SIDE + 1,
            most: MAX_OUTPUT_SIDE,
        },
    );
    assert_eq!(
        Refusal::OutputSidePastBound {
            width: 1,
            height: MAX_OUTPUT_SIDE + 1,
            most: MAX_OUTPUT_SIDE,
        }
        .to_string(),
        "an output's side is 8192 pixels at most: 1 × 8193 was asked"
    );

    for output in [second, defaults] {
        assert_eq!(
            compositor.command(agent, Command::RemoveOutput(output)),
            Ok(Done::Applied)
        );
    }
    let agents: Vec<OutputId> = compositor
        .output_descriptions()
        .iter()
        .filter(|output| output.seat == agent.seat)
        .map(|output| output.id)
        .collect();
    assert_eq!(agents, [first]);
    run_armed_deadlines(&mut compositor);
    compositor.take_events();

    assert_refused(
        &mut compositor,
        agent,
        Command::RemoveOutput(first),
        Refusal::LastOutputOfSeat(first),
    );
    assert_refused(
        &mut compositor,
        agent,
        Command::RemoveOutput(second),
        Refusal::OutputNotOnSeat(second, agent.seat),
    );
    for command in [
        Command::RemoveOutput(OUTPUT),
        Command::ConfigureOutput {
            output: OUTPUT,
            settings: rate_alone,
        },
    ] {
        assert_refused(
            &mut compositor,
            agent,
            command,
            Refusal::OutputNotOnSeat(OUTPUT, agent.seat),
        );
    }
    assert_refused(
        &mut compositor,
        owner(),
        Command::RemoveOutput(first),
        Refusal::OutputNotOnSeat(first, OWNER_SEAT),
    );
}

/// The values a command gives are checked before anything is made: one out of its range is
/// refused in the words of `--output`, a side past the renderer's limit as an invalid output,
/// and an output past the most Yuna keeps as such. The owner's seat is bound by these alone: it
/// takes a side past an agent's bound.
#[test]
fn an_outputs_values_the_renderer_and_the_count_of_outputs_bound_every_seat() {
    let mut compositor = manual_compositor();
    compositor.watch_events();
    run_armed_deadlines(&mut compositor);
    compositor.take_events();
    let (agent, _) = agents_seat(&mut compositor);
    compositor.take_events();

    let mut scaled = OutputSettings::default();
    scaled.scale = Some(9.0);
    assert_refused(
        &mut compositor,
        agent,
        Command::AddOutput(scaled),
        Refusal::InvalidOutputValue("a scale of 9 is outside 0.25–8".to_owned()),
    );
    let mut fixed = OutputSettings::default();
    fixed.vrr_min = Some(0.0);
    let refused = compositor.command(agent, Command::AddOutput(fixed));
    assert!(
        matches!(refused, Err(Refusal::InvalidOutputValue(_))),
        "an output added refuses a VRR range from 0: {refused:?}"
    );
    let too_wide = compositor.command(owner(), Command::AddOutput(sized(1_000_000, 1)));
    assert!(
        matches!(
            &too_wide,
            Err(Refusal::OutputPastRendererLimit {
                width: 1_000_000,
                height: 1,
                ..
            })
        ),
        "{too_wide:?}"
    );
    assert!(too_wide.expect_err("refused").to_string().starts_with(
        "invalid output: an output of 1000000 × 1 pixels is larger than the renderer's limit of"
    ),);
    assert_eq!(compositor.next_deadline(), None);
    assert_eq!(compositor.take_events(), Vec::<Event>::new());

    let past_agents_side = add(&mut compositor, owner(), sized(MAX_OUTPUT_SIDE + 1, 1));
    assert_eq!(described(&compositor, past_agents_side).seat, OWNER_SEAT);
    run_armed_deadlines(&mut compositor);
    compositor.take_events();

    while compositor.outputs().len() < MAX_OUTPUTS {
        add(&mut compositor, agent, sized(1, 1));
    }
    run_armed_deadlines(&mut compositor);
    compositor.take_events();
    assert_refused(
        &mut compositor,
        agent,
        Command::AddOutput(sized(1, 1)),
        Refusal::TooManyOutputs(MAX_OUTPUTS),
    );
    assert_refused(
        &mut compositor,
        owner(),
        Command::AddOutput(sized(1, 1)),
        Refusal::TooManyOutputs(MAX_OUTPUTS),
    );
    assert_eq!(
        Refusal::TooManyOutputs(MAX_OUTPUTS).to_string(),
        "Yuna has 16 outputs already, the most it keeps"
    );
}

/// On an agent's seat, every command that names a workspace, a special one included, is refused a
/// name past `MAX_WORKSPACE_NAME` bytes of UTF-8, nothing changed and nothing armed, before the
/// window or the output it names is checked; at the bound, each is taken. The owner's seat has no
/// such bound.
#[test]
fn a_workspaces_name_past_its_bound_is_refused_on_an_agents_seat() {
    let mut compositor = manual_compositor();
    compositor.watch_events();
    let (agent, first) = agents_seat(&mut compositor);
    let mut client = Client::connect_to(&mut compositor, agent.seat);
    open_and_commit(&mut compositor, &mut client, RED);
    run_armed_deadlines(&mut compositor);
    let window = compositor
        .windows()
        .iter()
        .find(|window| window.seat == agent.seat)
        .expect("the agent's window")
        .id;
    compositor.take_events();
    let naming = |name: &str| {
        let name = name.to_owned();
        [
            Command::AddWorkspace {
                name: name.clone(),
                output: Some(first),
            },
            Command::FocusWorkspace(name.clone()),
            Command::MoveWindowToWorkspace {
                window: Some(window),
                workspace: name.clone(),
            },
            Command::MoveWindowToSpecial {
                window: Some(window),
                special: name.clone(),
            },
            Command::ToggleSpecial(name.clone()),
            Command::RemoveWorkspace(name),
        ]
    };
    let past = "w".repeat(MAX_WORKSPACE_NAME + 1);
    let refused = Refusal::WorkspaceNamePastBound {
        bytes: MAX_WORKSPACE_NAME + 1,
        most: MAX_WORKSPACE_NAME,
    };
    assert_eq!(
        refused.to_string(),
        "a workspace's name is 256 bytes at most in UTF-8: this one takes 257"
    );
    // Before the reach: an unknown window, and the owner's output.
    let beyond_reach = [
        Command::MoveWindowToWorkspace {
            window: Some(WindowId(999)),
            workspace: past.clone(),
        },
        Command::AddWorkspace {
            name: past.clone(),
            output: Some(OUTPUT),
        },
    ];
    for command in naming(&past).into_iter().chain(beyond_reach) {
        assert_refused(&mut compositor, agent, command, refused.clone());
    }
    // Past the bound in bytes, within it in characters.
    let past_in_bytes = "é".repeat(MAX_WORKSPACE_NAME / 2 + 1);
    for command in naming(&past_in_bytes) {
        assert_refused(
            &mut compositor,
            agent,
            command,
            Refusal::WorkspaceNamePastBound {
                bytes: MAX_WORKSPACE_NAME + 2,
                most: MAX_WORKSPACE_NAME,
            },
        );
    }
    let workspaces = |compositor: &Compositor, caller: Caller| -> Vec<Option<String>> {
        let outputs = compositor.output_descriptions();
        outputs
            .iter()
            .filter(|output| output.seat == caller.seat)
            .flat_map(|output| {
                compositor
                    .layout()
                    .workspaces(output.id)
                    .expect("the output's workspaces")
            })
            .map(|workspace| workspace.name)
            .collect()
    };
    assert!(!workspaces(&compositor, agent).contains(&Some(past.clone())));

    let at = "a".repeat(MAX_WORKSPACE_NAME);
    for command in naming(&at) {
        assert_eq!(
            compositor.command(agent, command.clone()),
            Ok(Done::Applied),
            "{command:?}"
        );
    }
    for command in [
        Command::AddWorkspace {
            name: past.clone(),
            output: None,
        },
        Command::FocusWorkspace(past.clone()),
    ] {
        assert_eq!(compositor.command(owner(), command), Ok(Done::Applied));
    }
    assert!(workspaces(&compositor, owner()).contains(&Some(past)));
}

/// Past the pixels' bound, which the owner's outputs, unbounded, may pass alone, an agent's seat
/// configures its output when the change adds no pixels: a rate alone, a smaller size, another
/// shape of no more pixels; one pixel more is refused, nothing changed, and an output added
/// however small. Nothing is drawn after the owner's large outputs come: their buffers, 512 MiB,
/// are made but never filled.
#[test]
fn an_output_configured_past_the_pixels_bound_is_taken_when_it_gains_none() {
    let mut compositor = manual_compositor();
    let (agent, first) = agents_seat(&mut compositor);
    for _ in 0..2 {
        add(
            &mut compositor,
            owner(),
            sized(MAX_OUTPUT_SIDE, MAX_OUTPUT_SIDE),
        );
    }
    let total: u64 = compositor
        .output_descriptions()
        .iter()
        .map(|output| u64::from(output.mode.width()) * u64::from(output.mode.height()))
        .sum();
    assert!(total > MAX_OUTPUT_PIXELS, "{total} pixels");

    let configure = |settings| Command::ConfigureOutput {
        output: first,
        settings,
    };
    let mut rate_alone = OutputSettings::default();
    rate_alone.rate = Some(120.0);
    for (settings, size) in [
        (rate_alone, (1_920, 1_080)),
        (sized(1_280, 720), (1_280, 720)),
        (sized(720, 1_280), (720, 1_280)),
    ] {
        assert_eq!(
            compositor.command(agent, configure(settings)),
            Ok(Done::Applied),
            "{settings:?}"
        );
        let mode = described(&compositor, first).mode;
        assert_eq!((mode.width(), mode.height()), size);
    }
    assert_eq!(described(&compositor, first).mode.rate(), 120.0);

    let outputs = compositor.output_descriptions();
    let larger = compositor.command(agent, configure(sized(721, 1_280)));
    assert_eq!(
        larger,
        Err(Refusal::OutputPixelsPastBound {
            width: 721,
            height: 1_280,
            total: total - 1_920 * 1_080 + 721 * 1_280,
            most: MAX_OUTPUT_PIXELS,
            outputs: MAX_OUTPUTS,
        })
    );
    let added = compositor.command(agent, Command::AddOutput(sized(1, 1)));
    assert!(
        matches!(added, Err(Refusal::OutputPixelsPastBound { .. })),
        "{added:?}"
    );
    assert_eq!(compositor.output_descriptions(), outputs);
}

/// A caller of a seat Yuna does not hold, one never made or one removed, is refused
/// `UnknownSeat` before anything else is checked, whatever window, output or name its command
/// gives: nothing changes and nothing is armed.
#[test]
fn a_caller_of_no_seat_is_refused_before_anything_else() {
    let mut compositor = manual_compositor();
    compositor.watch_events();
    let (_, first) = agents_seat(&mut compositor);
    let removed = compositor.add_seat().expect("a seat");
    compositor.remove_seat(removed).expect("the seat removed");
    run_armed_deadlines(&mut compositor);
    compositor.take_events();
    let commands = [
        Command::FocusWindow(WindowId(999)),
        Command::Focus(Direction::Left),
        Command::AddWorkspace {
            name: "w".repeat(MAX_WORKSPACE_NAME + 1),
            output: Some(first),
        },
        Command::FocusWorkspace("one".to_owned()),
        Command::AddOutput(sized(MAX_OUTPUT_SIDE + 1, 1)),
        Command::RemoveOutput(first),
        Command::ConfigureOutput {
            output: OUTPUT,
            settings: sized(640, 360),
        },
        Command::Minimise(None),
    ];
    for seat in [SeatId(999), removed] {
        for command in commands.clone() {
            assert_refused(
                &mut compositor,
                Caller::on_seat(seat),
                command,
                Refusal::UnknownSeat(seat),
            );
        }
    }
}

/// An output the layout refuses, its corner past the layout's range, is refused with the
/// layout's reason, and spends no id: the next output made takes the id it would have had. Each
/// output added goes to the right of every output, so that adding one and removing the one
/// before moves the right edge on until the layout refuses the corner.
#[test]
fn an_output_the_layout_refuses_spends_no_id() {
    let mut compositor = manual_compositor();
    // 32,768 logical units wide, a buffer of 32 KiB.
    let mut wide = sized(MAX_OUTPUT_SIDE, 1);
    wide.scale = Some(0.25);
    let mut last = add(&mut compositor, owner(), wide);
    let refused = (0..64)
        .find_map(
            |_| match compositor.command(owner(), Command::AddOutput(wide)) {
                Ok(Done::OutputAdded(added)) => {
                    let before = std::mem::replace(&mut last, added);
                    assert_eq!(
                        compositor.command(owner(), Command::RemoveOutput(before)),
                        Ok(Done::Applied)
                    );
                    None
                }
                answer => Some(answer),
            },
        )
        .expect("the layout refuses a corner past its range");
    assert_eq!(
        refused,
        Err(Refusal::OutputRefusedByLayout(Box::new(
            Refusal::InvalidValue
        )))
    );
    assert_eq!(
        refused.expect_err("refused").to_string(),
        "invalid output: the layout refuses it: a value is not finite or out of range"
    );
    assert_eq!(
        compositor.command(owner(), Command::RemoveOutput(last)),
        Ok(Done::Applied)
    );
    let next = add(&mut compositor, owner(), sized(640, 360));
    assert_eq!(next, OutputId(last.0 + 1), "the refused output spent an id");
}
