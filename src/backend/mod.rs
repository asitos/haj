pub mod apt;
pub mod dnf;
pub mod pacman;
pub mod traits;

pub use traits::{BackendError, Capabilities, CommandPlan, PackageManager, TxOptions};

fn has_tool(bin: &str) -> bool {
    crate::core::binary_in_path(bin) || std::path::Path::new("/usr/bin").join(bin).is_file()
}

pub fn detect_backend() -> Result<Box<dyn PackageManager>, BackendError> {
    detect_backend_with_opts(None, None)
}

pub fn detect_backend_with_opts(
    root: Option<String>,
    config: Option<String>,
) -> Result<Box<dyn PackageManager>, BackendError> {
    if has_tool("pacman") {
        return Ok(Box::new(pacman::PacmanBackend::with_paths(root, config)?));
    }

    if has_tool("apt-get") {
        return Ok(Box::new(apt::AptBackend::with_paths(root, config)?));
    }

    if has_tool("dnf5") || has_tool("dnf") {
        return Ok(Box::new(dnf::DnfBackend::with_paths(root, config)?));
    }

    Err(BackendError::ExecutionError(
        1,
        "No supported package manager found.".to_string(),
    ))
}
