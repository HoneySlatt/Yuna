//! `yuna-init`: a seat's init, and each of its programs' guardian, as its arguments say. Yuna
//! starts it, beside its own executable, for each seat that runs programs; it is not run by hand
//! ([ADR-0175](../../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)).
//! Its logic is the library's, where it is tested: `yuna_process::run_yuna_init`.

fn main() -> std::process::ExitCode {
    yuna_process::run_yuna_init()
}
