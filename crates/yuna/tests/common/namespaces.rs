//! Whether the tests that need a user namespace can run here, shared by the files that start
//! Yuna in one: where none can be made, they are skipped, why printed, unless
//! [`REQUIRE_NAMESPACES`] turns the skip into a failure.

use std::ffi::OsString;
use std::process::{Command, Stdio};

/// The variable that turns every skip of what needs a user namespace into a failure, as in
/// `yuna-process`'s tests: CI sets it, after lifting Ubuntu's refusal of the namespaces.
pub const REQUIRE_NAMESPACES: &str = "YUNA_REQUIRE_NAMESPACES";

/// Skips what needs a user namespace, `why` printed; fails instead where [`REQUIRE_NAMESPACES`]
/// is `1`.
pub fn skip_namespaces(why: &str) {
    assert!(
        std::env::var_os(REQUIRE_NAMESPACES).is_none_or(|value| value != "1"),
        "{REQUIRE_NAMESPACES}=1, but {why}"
    );
    eprintln!("skipped: {why}");
}

/// Whether `wrapper`, `unshare` and its options, runs `true`: the namespaces it asks can be made
/// here. When not, the test is skipped as [`skip_namespaces`] says.
pub fn unshare_works(wrapper: &[OsString]) -> bool {
    let (program, options) = wrapper.split_first().expect("unshare");
    let ran = Command::new(program)
        .args(options)
        .arg("true")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match ran {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            skip_namespaces(&format!(
                "{wrapper:?} true failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
            false
        }
        Err(error) => {
            skip_namespaces(&format!("{wrapper:?} cannot run: {error}"));
            false
        }
    }
}
