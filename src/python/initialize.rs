use pyo3::ffi;
use std::{
    mem::MaybeUninit,
    path::{Path, PathBuf},
};

/// # Safety
/// Caller must own the process interpreter and invoke this once, before any Python work.
pub unsafe fn initialize(
    executable: &Path,
) -> Result<(PathBuf, *mut ffi::PyThreadState), Box<dyn std::error::Error>> {
    let root = executable
        .parent()
        .and_then(|p| p.parent())
        .ok_or("missing venv root")?;
    if !executable.is_absolute() || !executable.is_file() || !root.join("pyvenv.cfg").is_file() {
        return Err("expected an absolute interpreter path inside a venv".into());
    }
    let config = std::fs::read_to_string(root.join("pyvenv.cfg"))?;
    if !config.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, value)| {
            key.trim() == "include-system-site-packages"
                && value.trim().eq_ignore_ascii_case("false")
        })
    }) {
        return Err("venv must disable system site packages".into());
    }
    // SAFETY: the caller exclusively owns CPython. Initialize once on the owning
    // thread before scheduling work, clear the config even when initialization fails.
    let main_thread = unsafe {
        if ffi::Py_IsInitialized() != 0 {
            return Err("interpreter already initialized".into());
        }
        let mut config = MaybeUninit::<ffi::PyConfig>::uninit();
        let cfg = config.as_mut_ptr();
        ffi::PyConfig_InitIsolatedConfig(cfg);
        (*cfg).write_bytecode = 0;
        #[cfg(windows)]
        let status = {
            use std::os::windows::ffi::OsStrExt;
            let name: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
            ffi::PyConfig_SetString(cfg, &raw mut (*cfg).program_name, name.as_ptr())
        };
        #[cfg(unix)]
        let status = {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::CString::new(executable.as_os_str().as_bytes()).unwrap();
            ffi::PyConfig_SetBytesString(cfg, &raw mut (*cfg).program_name, name.as_ptr())
        };
        let status = if ffi::PyStatus_Exception(status) == 0 {
            ffi::Py_InitializeFromConfig(cfg)
        } else {
            status
        };
        ffi::PyConfig_Clear(cfg);
        if ffi::PyStatus_Exception(status) != 0 {
            return Err("isolated CPython initialization failed".into());
        }
        ffi::PyEval_SaveThread()
    };
    Ok((root.to_owned(), main_thread))
}
