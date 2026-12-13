//! `yuna-ipc`'s commands through `Compositor::command`
//! ([ADR-0146](../../../../docs/adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md)):
//! what a command with no window acts on, and what a caller sees when one is refused. Each
//! operation's own behaviour is the layout model's, tested there and in the stories that use it.

use yuna::{OWNER_SEAT, OutputMode};
use yuna_ipc::{Caller, Command, Event, Refusal};
use yuna_types::{Direction, OutputId, WindowId};

use crate::client::Client;
use crate::{RED, manual_compositor, open_and_commit, owner, run_armed_deadlines};

/// A command on a window that names none acts on the window the caller's seat focuses, as a key
/// binding does; the others keep their state.
#[test]
fn a_command_with_no_window_acts_on_the_focused_one() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    open_and_commit(&mut compositor, &mut client, RED);
    open_and_commit(&mut compositor, &mut client, RED);
    run_armed_deadlines(&mut compositor);
    let focused = compositor
        .layout()
        .focused(OWNER_SEAT)
        .expect("the last window opened is focused");
    let other = compositor
        .windows()
        .iter()
        .map(|window| window.id)
        .find(|&id| id != focused)
        .expect("a second window");

    compositor
        .command(
            owner(),
            Command::SetFloating {
                window: None,
                on: true,
            },
        )
        .expect("the focused window floats");

    let layout = compositor.layout();
    assert!(layout.window(focused).expect("still there").floating);
    assert!(!layout.window(other).expect("still there").floating);
}

/// A command on the focused window when the seat focuses none is refused, and says so.
#[test]
fn a_command_on_the_focused_window_when_none_is_focused_is_refused() {
    let mut compositor = manual_compositor();
    run_armed_deadlines(&mut compositor);
    for command in [
        Command::SetFullWidth {
            window: None,
            on: true,
        },
        Command::SetFullscreen {
            window: None,
            on: true,
        },
        Command::CloseWindow(None),
        Command::MoveWindowToWorkspace {
            window: None,
            workspace: "two".to_owned(),
        },
        Command::MoveWindowToSpecial {
            window: None,
            special: "scratch".to_owned(),
        },
    ] {
        assert_eq!(
            compositor.command(owner(), command.clone()),
            Err(Refusal::NoFocusedWindow),
            "{command:?}"
        );
    }
    assert_eq!(
        compositor.next_deadline(),
        None,
        "a refused command draws nothing"
    );
    assert_eq!(Refusal::NoFocusedWindow.to_string(), "no window is focused");
}

/// A refusal says what the layout refused, in the words MCP gives its agents.
#[test]
fn a_refused_command_says_why_in_the_layouts_words() {
    let mut compositor = manual_compositor();
    let refused = compositor
        .command(owner(), Command::RemoveWorkspace("nowhere".to_owned()))
        .expect_err("no such workspace");
    assert_eq!(refused, Refusal::UnknownWorkspace("nowhere".to_owned()));
    assert_eq!(refused.to_string(), "no workspace named \"nowhere\"");
    assert_eq!(
        compositor.command(owner(), Command::FocusWindow(WindowId(99))),
        Err(Refusal::WindowNotOnSeat(WindowId(99), OWNER_SEAT))
    );
    assert_eq!(
        compositor.command(owner(), Command::CloseWindow(Some(WindowId(99)))),
        Err(Refusal::WindowNotOnSeat(WindowId(99), OWNER_SEAT))
    );
}

/// The workspace below and above, on the focused output, as a key binding steps through them.
#[test]
fn a_relative_focus_steps_through_the_outputs_workspaces() {
    let mut compositor = manual_compositor();
    let output = compositor.outputs()[0];
    for name in ["one", "two"] {
        compositor
            .command(
                owner(),
                Command::AddWorkspace {
                    name: name.to_owned(),
                    output: Some(output),
                },
            )
            .expect("a new workspace");
    }
    let shown = |compositor: &yuna::Compositor| {
        compositor
            .layout()
            .workspaces(output)
            .expect("the output's workspaces")
            .into_iter()
            .find(|workspace| workspace.shown)
            .and_then(|workspace| workspace.name)
    };
    compositor
        .command(owner(), Command::FocusWorkspace("one".to_owned()))
        .expect("workspace one");
    compositor
        .command(owner(), Command::FocusWorkspaceRelative(Direction::Down))
        .expect("the workspace below");
    assert_eq!(shown(&compositor).as_deref(), Some("two"));
    compositor
        .command(owner(), Command::FocusWorkspaceRelative(Direction::Up))
        .expect("the workspace above");
    assert_eq!(shown(&compositor).as_deref(), Some("one"));
}

/// A refused command changes nothing, so nothing is drawn for it: no refresh is armed, and no
/// event is built for it.
#[test]
fn a_refused_command_arms_no_refresh() {
    let mut compositor = manual_compositor();
    compositor.watch_events();
    run_armed_deadlines(&mut compositor);
    assert_eq!(compositor.next_deadline(), None);
    // The output there is, told first.
    assert_ne!(compositor.take_events(), Vec::<Event>::new());
    for command in [
        Command::RemoveWorkspace("nowhere".to_owned()),
        Command::FocusWindow(WindowId(99)),
        Command::SetFloating {
            window: None,
            on: true,
        },
    ] {
        assert!(compositor.command(owner(), command).is_err());
    }
    assert_eq!(compositor.next_deadline(), None);
    assert_eq!(compositor.take_events(), Vec::<Event>::new());
}

/// Closing a window the layout holds but no client shows is refused as an unknown window: the
/// close is asked of a client, and there is none to ask. Nothing is drawn for it.
#[test]
fn closing_a_window_with_no_client_is_refused_as_unknown() {
    let mut compositor = manual_compositor();
    compositor
        .hold_window_id_in_layout(OWNER_SEAT, WindowId(1))
        .expect("the id is free");
    run_armed_deadlines(&mut compositor);
    assert_eq!(
        compositor.command(owner(), Command::CloseWindow(Some(WindowId(1)))),
        Err(Refusal::UnknownWindow(WindowId(1)))
    );
    assert_eq!(compositor.next_deadline(), None);
}

/// A caller reaches its own seat's windows and outputs alone: another seat's are refused as if
/// they did not exist, so that an agent's seat never reaches the owner's nor learns what it holds
/// ([ADR-0138](../../../../docs/adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)).
#[test]
fn a_caller_reaches_neither_the_windows_nor_the_outputs_of_another_seat() {
    let mut compositor = manual_compositor();
    let mut owners = Client::connect(&mut compositor);
    open_and_commit(&mut compositor, &mut owners, RED);
    run_armed_deadlines(&mut compositor);
    let owners_window = compositor.windows()[0].id;
    let owners_output = compositor.outputs()[0];
    let agent = compositor.add_seat().expect("an agent's seat");
    let agents_output = compositor
        .add_output(agent, yuna::OutputMode::default())
        .expect("the agent's output");
    let as_agent = yuna_ipc::Caller::on_seat(agent);
    let window = Some(owners_window);
    for command in [
        Command::FocusWindow(owners_window),
        Command::CloseWindow(window),
        Command::SetFullWidth { window, on: true },
        Command::SetFullscreen { window, on: true },
        Command::SetFloating { window, on: true },
        Command::MoveWindowToWorkspace {
            window,
            workspace: "spy".to_owned(),
        },
        Command::MoveWindowToSpecial {
            window,
            special: "spy".to_owned(),
        },
    ] {
        assert_eq!(command.window(), window, "{command:?} names the window");
        assert_eq!(
            compositor.command(as_agent, command.clone()),
            Err(Refusal::WindowNotOnSeat(owners_window, agent)),
            "{command:?}"
        );
    }
    for command in [
        Command::FocusOutput(owners_output),
        Command::AddWorkspace {
            name: "spy".to_owned(),
            output: Some(owners_output),
        },
    ] {
        assert_eq!(
            command.output(),
            Some(owners_output),
            "{command:?} names the output"
        );
        assert_eq!(
            compositor.command(as_agent, command.clone()),
            Err(Refusal::OutputNotOnSeat(owners_output, agent)),
            "{command:?}"
        );
    }
    assert_eq!(
        Refusal::WindowNotOnSeat(owners_window, agent).to_string(),
        format!("no window {} on seat {}", owners_window.0, agent.0)
    );
    let layout = compositor.layout();
    assert!(
        !layout
            .window(owners_window)
            .expect("still there")
            .fullscreen
    );
    assert_eq!(layout.focused(OWNER_SEAT), Some(owners_window));
    compositor
        .command(as_agent, Command::FocusOutput(agents_output))
        .expect("the agent's own output");
}

/// A command that would place a minimised window is refused with its reason, nothing changed; a
/// move of the window named brings it back first, since it focuses it, then moves it
/// ([ADR-0168](../../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
#[test]
fn a_command_on_a_minimised_window_is_refused_or_brings_it_back() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let w = open_and_commit(&mut compositor, &mut client, RED);
    open_and_commit(&mut compositor, &mut client, RED);
    run_armed_deadlines(&mut compositor);
    client.set_minimized(w);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    let minimised = WindowId(1);
    assert!(compositor.layout().is_minimised(minimised));

    for command in [
        Command::SetFullscreen {
            window: Some(minimised),
            on: true,
        },
        Command::SetFullWidth {
            window: Some(minimised),
            on: true,
        },
        Command::SetFloating {
            window: Some(minimised),
            on: true,
        },
    ] {
        assert_eq!(
            compositor.command(owner(), command),
            Err(Refusal::WindowMinimised)
        );
    }
    assert!(compositor.layout().is_minimised(minimised));

    compositor
        .command(
            owner(),
            Command::MoveWindowToWorkspace {
                window: Some(minimised),
                workspace: "two".to_owned(),
            },
        )
        .expect("the window comes back and moves");
    let info = compositor.layout().window(minimised).expect("still there");
    assert!(!info.minimised);
    assert_eq!(info.workspace.as_deref(), Some("two"));
    assert_eq!(compositor.layout().focused(OWNER_SEAT), Some(minimised));
}

/// `MoveWindowToOutput` moves a window to the workspace another output of the caller's seat
/// shows, and the seat follows it: that output is the active one, the window focused there.
/// Moved to the output it is on, it stays. A minimised window named comes back first, then moves
/// ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
#[test]
fn a_window_moved_to_another_output_of_the_seat_lands_on_the_workspace_it_shows() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    open_and_commit(&mut compositor, &mut client, RED);
    let second = open_and_commit(&mut compositor, &mut client, RED);
    run_armed_deadlines(&mut compositor);
    let main = compositor.outputs()[0];
    let side = compositor
        .add_output(OWNER_SEAT, OutputMode::default())
        .expect("a second output");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let (first_id, second_id) = (WindowId(1), WindowId(2));
    assert_eq!(compositor.layout().focused(OWNER_SEAT), Some(second_id));

    compositor
        .command(
            owner(),
            Command::MoveWindowToOutput {
                window: None,
                output: side,
            },
        )
        .expect("the focused window moves");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let layout = compositor.layout();
    let side_shown = layout
        .shown_workspaces(side)
        .expect("side's workspaces")
        .main
        .id;
    let place = layout.window_place(second_id).expect("its place");
    assert_eq!((place.output, place.workspace), (Some(side), side_shown));
    assert_eq!(layout.active_output(OWNER_SEAT), Some(side));
    assert_eq!(layout.focused(OWNER_SEAT), Some(second_id));
    assert_eq!(
        layout.window_place(first_id).expect("its place").output,
        Some(main)
    );
    let described = compositor
        .windows()
        .into_iter()
        .find(|description| description.id == second_id)
        .expect("the window is described");
    assert_eq!(described.output, Some(side), "shown there");

    // To the output it is on: it stays.
    compositor
        .command(
            owner(),
            Command::MoveWindowToOutput {
                window: Some(second_id),
                output: side,
            },
        )
        .expect("nothing to move");
    assert_eq!(compositor.layout().window_place(second_id), Some(place));

    // Minimised, it comes back first, then moves.
    client.set_minimized(second);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    assert!(compositor.layout().is_minimised(second_id));
    compositor
        .command(
            owner(),
            Command::MoveWindowToOutput {
                window: Some(second_id),
                output: main,
            },
        )
        .expect("the window comes back and moves");
    let layout = compositor.layout();
    let info = layout.window(second_id).expect("still there");
    assert!(!info.minimised);
    assert_eq!(info.output, Some(main));
    assert_eq!(layout.focused(OWNER_SEAT), Some(second_id));
}

/// ADR-0183's commands reach neither another seat's windows nor its outputs, nor an output or a
/// window that does not exist: each is refused as if it were not there, nothing changed and
/// nothing armed.
#[test]
fn the_commands_of_adr_0183_reach_neither_another_seats_windows_nor_outputs() {
    let mut compositor = manual_compositor();
    let mut owners = Client::connect(&mut compositor);
    open_and_commit(&mut compositor, &mut owners, RED);
    run_armed_deadlines(&mut compositor);
    let owners_window = compositor.windows()[0].id;
    let owners_output = compositor.outputs()[0];
    let agent = compositor.add_seat().expect("an agent's seat");
    let agents_output = compositor
        .add_output(agent, OutputMode::default())
        .expect("the agent's output");
    run_armed_deadlines(&mut compositor);
    owners.roundtrip(&mut compositor);
    assert_eq!(compositor.next_deadline(), None);
    let as_agent = Caller::on_seat(agent);
    let window = Some(owners_window);
    for command in [
        Command::Minimise(window),
        Command::SetFloatingSize {
            window,
            width: 640,
            height: 480,
        },
        Command::MoveWindowToOutput {
            window,
            output: agents_output,
        },
    ] {
        assert_eq!(
            compositor.command(as_agent, command.clone()),
            Err(Refusal::WindowNotOnSeat(owners_window, agent)),
            "{command:?}"
        );
        assert_eq!(compositor.next_deadline(), None, "{command:?}");
    }
    for output in [owners_output, OutputId(99)] {
        let command = Command::MoveWindowToOutput {
            window: None,
            output,
        };
        assert_eq!(
            compositor.command(as_agent, command.clone()),
            Err(Refusal::OutputNotOnSeat(output, agent)),
            "{command:?}"
        );
        assert_eq!(compositor.next_deadline(), None, "{command:?}");
    }
    // The owner's window, named, to the agent's output: the owner reaches no output of the agent.
    let to_agents_output = Command::MoveWindowToOutput {
        window,
        output: agents_output,
    };
    assert_eq!(
        compositor.command(owner(), to_agents_output),
        Err(Refusal::OutputNotOnSeat(agents_output, OWNER_SEAT))
    );
    assert_eq!(compositor.next_deadline(), None);
    let layout = compositor.layout();
    assert!(!layout.is_minimised(owners_window));
    assert_eq!(
        layout
            .window_place(owners_window)
            .expect("its place")
            .output,
        Some(owners_output)
    );
}

/// `MoveWindowToOutput` with no window, while the caller's seat focuses none, is refused
/// `NoFocusedWindow`, to any output of the seat, and arms nothing.
#[test]
fn a_move_to_an_output_with_no_window_focused_is_refused_and_arms_nothing() {
    let mut compositor = manual_compositor();
    let side = compositor
        .add_output(OWNER_SEAT, OutputMode::default())
        .expect("a second output");
    run_armed_deadlines(&mut compositor);
    assert_eq!(compositor.layout().focused(OWNER_SEAT), None);
    assert_eq!(compositor.next_deadline(), None);
    for output in [compositor.outputs()[0], side] {
        let command = Command::MoveWindowToOutput {
            window: None,
            output,
        };
        assert_eq!(
            compositor.command(owner(), command.clone()),
            Err(Refusal::NoFocusedWindow),
            "{command:?}"
        );
        assert_eq!(compositor.next_deadline(), None, "{command:?} arms nothing");
    }
}
