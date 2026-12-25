//! Which GPU `--gpu` draws on
//! ([ADR-0201](../../../../docs/adr/0201-the-gpu-that-gpu-draws-on-the-one-named-else-the-primary.md)):
//! the one whose render node was named, else the primary one, the GPU the firmware showed the boot
//! on, else the first the driver lists. Both renderers choose by it. Nothing here opens a device: it
//! compares paths and reads one sysfs file a node.

use std::fs;
use std::path::{Path, PathBuf};

/// Where the kernel lists the DRM nodes, each with its device's folder under it.
pub(super) const SYS_CLASS_DRM: &str = "/sys/class/drm";

/// How the GPU drawn on was chosen, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chosen {
    /// Its render node was named, `--gpu=NODE`.
    Asked,
    /// The firmware showed the boot on it: its PCI device's `boot_vga` is 1.
    Primary,
    /// No GPU is marked primary; the first the driver lists.
    First,
}

/// The index, among `nodes`, the render nodes of the GPUs EGL or Vulkan lists in its order, of the
/// GPU to draw on, and how it was chosen. `asked` is `--gpu=NODE`'s node; the primary GPU is read
/// from `sys_class_drm`. Refused, with a reason that names every node, when `nodes` is empty or none
/// of them is `asked`.
pub(super) fn choose(
    nodes: &[PathBuf],
    asked: Option<&Path>,
    sys_class_drm: &Path,
) -> Result<(usize, Chosen), String> {
    if nodes.is_empty() {
        return Err("no GPU with a render node that the renderer draws on".to_owned());
    }
    let Some(asked) = asked else {
        let primary = nodes
            .iter()
            .position(|node| is_boot_vga(sys_class_drm, node));
        return Ok(primary.map_or((0, Chosen::First), |index| (index, Chosen::Primary)));
    };
    // Links, such as /dev/dri/by-path/'s, are followed; a node that cannot be resolved is
    // compared as it is.
    let wanted = fs::canonicalize(asked).map_err(|e| format!("--gpu={}: {e}", asked.display()))?;
    nodes
        .iter()
        .position(|node| fs::canonicalize(node).unwrap_or_else(|_| node.clone()) == wanted)
        .map(|index| (index, Chosen::Asked))
        .ok_or_else(|| {
            let listed: Vec<String> = nodes.iter().map(|n| n.display().to_string()).collect();
            format!(
                "--gpu={} is not the render node of a GPU the renderer draws on; they are {}",
                asked.display(),
                listed.join(", ")
            )
        })
}

/// Whether the firmware showed the boot on the GPU whose render node is `node`: its device's
/// `boot_vga` under `sys_class_drm` reads 1. False where the file is missing, as for a GPU that
/// is not on PCI.
fn is_boot_vga(sys_class_drm: &Path, node: &Path) -> bool {
    let Some(name) = node.file_name() else {
        return false;
    };
    fs::read_to_string(sys_class_drm.join(name).join("device/boot_vga"))
        .is_ok_and(|value| value.trim() == "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for `name`, emptied: a fake `/sys/class/drm` and `/dev/dri`.
    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("yuna-gpu-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Writes a fake sysfs entry for each `(node, boot_vga)`, `None` for no `boot_vga` file.
    fn sysfs(root: &Path, entries: &[(&str, Option<&str>)]) {
        for (node, boot_vga) in entries {
            let device = root.join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            if let Some(value) = boot_vga {
                fs::write(device.join("boot_vga"), value).unwrap();
            }
        }
    }

    fn nodes(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| PathBuf::from("/dev/dri").join(n))
            .collect()
    }

    #[test]
    fn the_primary_gpu_is_taken_even_when_egl_lists_another_first() {
        let sys = folder("primary");
        sysfs(
            &sys,
            &[("renderD129", Some("0\n")), ("renderD128", Some("1\n"))],
        );
        let listed = nodes(&["renderD129", "renderD128"]);
        assert_eq!(choose(&listed, None, &sys), Ok((1, Chosen::Primary)));
    }

    #[test]
    fn without_a_primary_gpu_the_first_is_taken() {
        let sys = folder("first");
        sysfs(&sys, &[("renderD128", Some("0")), ("renderD129", None)]);
        let listed = nodes(&["renderD128", "renderD129"]);
        assert_eq!(choose(&listed, None, &sys), Ok((0, Chosen::First)));
        // No sysfs at all: still the first.
        assert_eq!(
            choose(&listed, None, &sys.join("missing")),
            Ok((0, Chosen::First))
        );
    }

    #[test]
    fn no_gpu_is_refused() {
        let sys = folder("none");
        assert!(choose(&[], None, &sys).is_err());
    }

    #[test]
    fn the_asked_node_is_found_through_a_link() {
        let root = folder("asked");
        let dri = root.join("dri");
        fs::create_dir_all(dri.join("by-path")).unwrap();
        for node in ["renderD128", "renderD129"] {
            fs::write(dri.join(node), "").unwrap();
        }
        std::os::unix::fs::symlink("../renderD128", dri.join("by-path/pci-render")).unwrap();
        let listed = vec![dri.join("renderD129"), dri.join("renderD128")];
        let sys = root.join("sys");
        assert_eq!(
            choose(&listed, Some(&dri.join("renderD128")), &sys),
            Ok((1, Chosen::Asked))
        );
        assert_eq!(
            choose(&listed, Some(&dri.join("by-path/pci-render")), &sys),
            Ok((1, Chosen::Asked))
        );
    }

    #[test]
    fn a_node_no_gpu_has_is_refused_with_the_nodes_named() {
        let root = folder("refused");
        let dri = root.join("dri");
        fs::create_dir_all(&dri).unwrap();
        for node in ["renderD128", "card1"] {
            fs::write(dri.join(node), "").unwrap();
        }
        let listed = vec![dri.join("renderD128")];
        let sys = root.join("sys");
        // A display device, which Yuna never opens headless.
        let reason = choose(&listed, Some(&dri.join("card1")), &sys).unwrap_err();
        assert!(reason.contains("card1"), "{reason}");
        assert!(reason.contains("renderD128"), "{reason}");
        // A path that does not exist.
        let reason = choose(&listed, Some(&dri.join("renderD200")), &sys).unwrap_err();
        assert!(reason.contains("renderD200"), "{reason}");
    }
}
