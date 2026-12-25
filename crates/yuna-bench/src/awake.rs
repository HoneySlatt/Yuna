//! The GPU kept awake while a game is measured, by a program of its own beside every compositor,
//! the same for each: `keep_awake`, an example of `yuna-render`, which the bench builds as it
//! builds Yuna and depends on no more.
//!
//! After a pause between two frames, the kernel counts more GPU time for the same work, more or
//! less as each compositor's pauses fall: its figures ranked nothing until the GPU had none
//! ([ADR-0209](../../../docs/adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)).
//! The program is the bench's child, so [`crate::machine`] does not count it among the other
//! programs that disturb a run.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::sandbox::{RENDER_NODE, ShellPaths};

/// The program running; stopped when dropped.
#[derive(Debug)]
pub struct KeptAwake {
    child: Child,
}

impl KeptAwake {
    /// Starts `program` on the bench's GPU and waits until it has drawn once.
    pub fn start(program: &Path, shell: &ShellPaths) -> Result<KeptAwake, String> {
        let child = Command::new(program)
            .arg(RENDER_NODE)
            .env_clear()
            .env("LD_LIBRARY_PATH", &shell.library_path)
            .env("VK_DRIVER_FILES", shell.radv())
            .env("VK_LOADER_LAYERS_DISABLE", "~implicit~")
            // Its end tells the program to stop, the bench killed outright included.
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", program.display()))?;
        let mut kept = KeptAwake { child };
        let mut line = String::new();
        if let Some(output) = kept.child.stdout.take() {
            // Ends without a line if the program does.
            BufReader::new(output)
                .read_line(&mut line)
                .map_err(|e| format!("{}: {e}", program.display()))?;
        }
        if line.trim() == "ready" {
            Ok(kept)
        } else {
            Err(format!("{} never drew", program.display()))
        }
    }

    /// An error if the program ended: what was measured since may have had pauses.
    pub fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => Err(format!(
                "the program that keeps the GPU awake ended with {status}"
            )),
            Err(e) => Err(format!("the program that keeps the GPU awake: {e}")),
        }
    }
}

impl Drop for KeptAwake {
    fn drop(&mut self) {
        // It may have ended already: nothing is left to stop then.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::KeptAwake;
    use crate::testing;

    /// A program of `script`, in a folder of its own. A shell writes it: written here, the file would
    /// be open in any child that another test starts meanwhile, and Linux runs no program that is
    /// still open for writing.
    fn program(name: &str, script: &str) -> PathBuf {
        let path = testing::folder(name).join("keep_awake");
        // The test's own shell: the environment is cleared, `PATH` with it.
        let shell = std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .map(|folder| PathBuf::from(folder).join("sh"))
            .find(|path| path.exists())
            .expect("a shell");
        let written = Command::new(&shell)
            .args([
                "-c",
                r#"printf '#!%s\n%s\n' "$1" "$2" > "$0" && chmod 700 "$0""#,
            ])
            .arg(&path)
            .arg(&shell)
            .arg(script)
            .status()
            .expect("the shell runs");
        assert!(written.success(), "a program");
        path
    }

    #[test]
    fn a_program_that_draws_runs_until_it_is_dropped() {
        let program = program("awake-draws", "echo ready; read -r _");
        let mut kept = KeptAwake::start(&program, &testing::shell()).expect("started");
        assert_eq!(kept.check(), Ok(()));
        let process = PathBuf::from(format!("/proc/{}", kept.child.id()));
        assert!(process.exists());
        drop(kept);
        assert!(!process.exists());
    }

    #[test]
    fn a_program_that_never_draws_is_an_error() {
        let program = program("awake-never", "exit 1");
        let error = KeptAwake::start(&program, &testing::shell()).expect_err("it never drew");
        assert!(error.ends_with("never drew"), "{error}");
    }

    #[test]
    fn a_program_that_ends_while_a_game_is_measured_is_an_error() {
        let program = program("awake-ends", "echo ready");
        let mut kept = KeptAwake::start(&program, &testing::shell()).expect("started");
        let deadline = Instant::now() + Duration::from_secs(5);
        while kept.check().is_ok() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(kept.check().is_err());
    }
}
