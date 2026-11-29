pub mod apt;
pub mod dnf;
pub mod pacman;
pub mod traits;

pub use traits::{BackendError, Capabilities, CommandPlan, PackageManager, TxOptions};

pub fn detect_backend() -> Result<Box<dyn PackageManager>, BackendError> {
    detect_backend_with_opts(None, None)
}

pub fn detect_backend_with_opts(
    root: Option<String>,
    config: Option<String>,
) -> Result<Box<dyn PackageManager>, BackendError> {
    if std::path::Path::new("/usr/bin/pacman").exists() {
        return Ok(Box::new(pacman::PacmanBackend::with_paths(root, config)?));
    }

    if std::path::Path::new("/usr/bin/apt-get").exists() {
        return Ok(Box::new(apt::AptBackend::new()?));
    }

    if std::path::Path::new("/usr/bin/dnf5").exists()
        || std::path::Path::new("/usr/bin/dnf").exists()
    {
        return Ok(Box::new(dnf::DnfBackend::new()?));
    }

    Err(BackendError::ExecutionError(
        1,
        "No supported package manager found.".to_string(),
    ))
}
