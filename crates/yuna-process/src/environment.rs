//! The variables of Yuna's environment that everything Yuna starts keeps: what a program needs to
//! find itself, its libraries, its locale and its drivers. Each kind of program adds its own: an
//! agent's programs their user's and the system's settings, Xwayland its home and cache. Yuna's
//! other variables, those of the program that started Yuna among them, reach nothing it starts.

use std::ffi::OsStr;

/// The variables everything Yuna starts keeps: its search path, its locale, its libraries'
/// path, xkbcommon's rules, and the drivers' paths and switches that Mesa and libglvnd read.
pub const SHARED_VARIABLES: &[&str] = &[
    "PATH",
    "LANG",
    "LANGUAGE",
    "LOCALE_ARCHIVE",
    "LD_LIBRARY_PATH",
    "XKB_CONFIG_ROOT",
    "LIBGL_DRIVERS_PATH",
    "LIBGL_ALWAYS_SOFTWARE",
    "GBM_BACKENDS_PATH",
    "__EGL_VENDOR_LIBRARY_FILENAMES",
    "__EGL_VENDOR_LIBRARY_DIRS",
];

/// The prefixes of the variables everything Yuna starts keeps: the locale's categories, and the
/// settings of Vulkan's loader and of Mesa.
pub const SHARED_PREFIXES: &[&str] = &["LC_", "VK_", "MESA_"];

/// Whether a program keeps Yuna's variable `name`: one of [`SHARED_VARIABLES`], one under
/// [`SHARED_PREFIXES`], or one of `own`, the kind of program's own additions. A name that is not
/// UTF-8 is never kept.
pub fn is_kept(name: &OsStr, own: &[&str]) -> bool {
    name.to_str().is_some_and(|name| {
        SHARED_VARIABLES.contains(&name)
            || own.contains(&name)
            || SHARED_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_variable_a_prefixed_one_and_an_own_one_are_kept_and_no_other() {
        assert!(is_kept(OsStr::new("PATH"), &[]));
        assert!(is_kept(OsStr::new("LC_TIME"), &[]));
        assert!(is_kept(OsStr::new("MESA_LOADER_DRIVER_OVERRIDE"), &[]));
        assert!(is_kept(OsStr::new("HOME"), &["HOME"]));
        assert!(!is_kept(OsStr::new("HOME"), &[]));
        assert!(!is_kept(OsStr::new("CARGO"), &["HOME"]));
        assert!(!is_kept(OsStr::new("LC"), &[]));
        let not_utf8 = <OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"PATH\xff");
        assert!(!is_kept(not_utf8, &["PATH\u{fffd}"]));
    }
}
