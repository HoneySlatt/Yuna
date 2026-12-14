//! The counted programs' cases: the layout's and motion's operations, counted by callgrind, and
//! the scene's latch, counted by callgrind and DHAT
//! ([ADR-0189](../../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
//! Each case of a build's `operations`, `motion_operations` and `latch` programs
//! (`crates/yuna-layout/examples/operations.rs`, `crates/yuna-motion/examples/motion_operations.rs`,
//! `crates/yuna-scene/examples/latch.rs`) is run twice under each of its tools, `n` and `2n`
//! repeats, so that the difference over `n` is one operation's, or one repeat of a latch's case,
//! instructions and allocations, the setup left out.
//!
//! Each run's digest says what the operations did; two builds whose digests differ did not do
//! the same work, and the figure is void.
//!
//! The latch's program names two functions whose work is not counted whole. Its digest, in
//! `latch::uncounted`, is counted by neither tool: callgrind's collection is toggled off while it
//! runs, and DHAT's blocks allocated under it are left out (`valgrind.rs`). Its batch, written and
//! applied in `latch::allocations_uncounted`, is counted in instructions, a repeat's being the
//! whole case, but its allocations are left out: applying a batch may allocate, and ADR-0189's
//! first check is on the latch and the list's return. A build whose program lacks either
//! function, or whose stacks do not show it, counts that work too: more, never less.

use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use super::figures::Kind;
use super::scenario::Outcome;
use super::valgrind::{self, Tool};

/// The repeats of the shorter run of each program's cases; the longer makes twice as many.
pub fn repeats(program: &str) -> u64 {
    match program {
        // An update at 10,000 windows costs what 10 of the layout's operations at 1,000 do.
        "motion_operations" => 10,
        // A latch at 1,500 drawn windows costs tens of the layout's operations; the scene's
        // tables are not keyed at random, so its counts repeat from run to run.
        "latch" => 20,
        // A case's setup counts a few hundred instructions more or less from run to run, its hash
        // maps keyed at random: 50 repeats make that a few an operation.
        _ => 50,
    }
}

/// The tools that count `program`'s cases, those of the kinds of figure each case gives
/// (`figures.rs`): callgrind, and DHAT too for the latch, whose warm latches must allocate
/// nothing.
pub fn tools(program: &str) -> Vec<Tool> {
    super::figures::operation_kinds(program)
        .iter()
        .filter_map(Kind::tool)
        .collect()
}

/// The function of `program` whose work neither tool counts, as valgrind names it.
fn uncounted(program: &str) -> Option<&'static str> {
    (program == "latch").then_some("latch::uncounted")
}

/// The function of `program` whose instructions callgrind counts and whose allocations DHAT
/// leaves out, as valgrind names it.
fn allocations_uncounted(program: &str) -> Option<&'static str> {
    (program == "latch").then_some("latch::allocations_uncounted")
}

/// The cases `program` lists.
pub fn cases(program: &Path) -> Result<Vec<String>, String> {
    let output = Command::new(program)
        .arg("--list")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    if !output.status.success() {
        return Err(format!("{} --list failed", program.display()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The arguments `tool` takes beside valgrind's [`command`](valgrind::command) to leave
/// `uncounted` out of its counts: callgrind toggles its collection off on entering the
/// function, and on again on leaving it (a toggle starts with collection off unless told
/// otherwise, after it); DHAT keeps stacks deep enough to show it under the batch's allocations.
fn leaving_out(tool: Tool, uncounted: &str) -> Vec<String> {
    match tool {
        Tool::Callgrind => vec![
            format!("--toggle-collect={uncounted}"),
            "--collect-atstart=yes".to_owned(),
        ],
        Tool::Dhat => vec!["--num-callers=64".to_owned()],
    }
}

/// Runs `case` of `program`, the program named `name`, `repeats` times under `tool`, its files
/// in `folder`: its digest, and its instructions (`instructions`) under callgrind, or its blocks
/// and bytes allocated (`blocks`, `bytes`) under DHAT.
pub fn run(
    program: &Path,
    name: &str,
    valgrind: &Path,
    tool: Tool,
    case: &str,
    repeats: u64,
    folder: &Path,
) -> Outcome {
    let started = Instant::now();
    let mut outcome = Outcome::default();
    let uncounted = uncounted(name);
    let left_out_of_dhat: Vec<&str> = uncounted
        .into_iter()
        .chain(allocations_uncounted(name))
        .collect();
    let result = (|| -> Result<(), String> {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut command = valgrind::command(valgrind, tool, folder);
        if let Some(function) = uncounted {
            command.extend(leaving_out(tool, function));
        }
        let errors =
            File::create(folder.join("stderr.log")).map_err(|e| format!("stderr.log: {e}"))?;
        let output = Command::new(&command[0])
            .args(&command[1..])
            .arg(program)
            .arg(case)
            .arg(repeats.to_string())
            .env_clear()
            .stdin(Stdio::null())
            .stderr(errors)
            .output()
            .map_err(|e| format!("valgrind: {e}"))?;
        if !output.status.success() {
            return Err(format!("{case} ended with {}", output.status));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        outcome.digest = Some(
            stdout
                .lines()
                .find_map(|line| line.strip_prefix("digest "))
                .ok_or_else(|| format!("{case} printed no digest"))?
                .trim()
                .to_owned(),
        );
        let mut processes = 0;
        for file in valgrind::files(folder, tool) {
            let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let read = |e: String| format!("{}: {e}", file.display());
            match tool {
                Tool::Callgrind => {
                    let counted = valgrind::read_callgrind(&text).map_err(read)?;
                    if valgrind::runs(&counted.command, program) {
                        outcome
                            .readings
                            .insert("instructions".to_owned(), counted.total as f64);
                        processes += 1;
                    }
                }
                Tool::Dhat => {
                    let counted =
                        valgrind::read_dhat(&text, program, &left_out_of_dhat).map_err(read)?;
                    if valgrind::runs(&counted.command, program) {
                        outcome
                            .readings
                            .insert("blocks".to_owned(), counted.blocks as f64);
                        outcome
                            .readings
                            .insert("bytes".to_owned(), counted.bytes as f64);
                        processes += 1;
                    }
                }
            }
        }
        if processes != 1 {
            return Err(format!(
                "{processes} {} files of {case}, not 1",
                tool.name()
            ));
        }
        Ok(())
    })();
    if let Err(error) = result {
        outcome.readings.clear();
        outcome.error = Some(error);
    }
    outcome.seconds = started.elapsed().as_secs_f64();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latch_is_counted_by_both_tools_its_batch_left_out_of_allocations_alone() {
        assert_eq!(tools("latch"), [Tool::Callgrind, Tool::Dhat]);
        assert_eq!(tools("operations"), [Tool::Callgrind]);
        assert_eq!(tools("motion_operations"), [Tool::Callgrind]);
        assert_eq!(uncounted("latch"), Some("latch::uncounted"));
        assert_eq!(uncounted("operations"), None);
        // The batch's instructions are counted: callgrind toggles the digest's function alone.
        assert_eq!(
            allocations_uncounted("latch"),
            Some("latch::allocations_uncounted")
        );
        assert_eq!(allocations_uncounted("operations"), None);
        assert_eq!(allocations_uncounted("motion_operations"), None);
        // callgrind's toggle starts with collection off unless the flag after it says on.
        let callgrind = leaving_out(Tool::Callgrind, "latch::uncounted");
        assert_eq!(
            callgrind,
            ["--toggle-collect=latch::uncounted", "--collect-atstart=yes"]
        );
        assert_eq!(
            leaving_out(Tool::Dhat, "latch::uncounted"),
            ["--num-callers=64"]
        );
    }
}
