//! Source checkout updater: no binary downloads, no reset, no user changes discarded.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};
pub const REPOSITORY: &str = "https://github.com/qhozek/atarustia.git";
pub static MAINTENANCE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DEFAULT_BUILD_TIMEOUT_SECS: u64 = 1800;
fn build_timeout(value: Option<&str>) -> Result<Duration> {
    let seconds = match value {
        None => DEFAULT_BUILD_TIMEOUT_SECS,
        Some(value) => value
            .parse::<u64>()
            .context("ATARUSTIA_BUILD_TIMEOUT_SECS must be an integer in 60..=86400")?,
    };
    ensure!(
        (60..=86400).contains(&seconds),
        "ATARUSTIA_BUILD_TIMEOUT_SECS must be in 60..=86400"
    );
    Ok(Duration::from_secs(seconds))
}
async fn validate_origin(root: &Path) -> Result<()> {
    validate_origin_url(root, REPOSITORY).await
}
async fn validate_origin_url(root: &Path, expected: &str) -> Result<()> {
    let url = git(root, &["remote", "get-url", "origin"]).await?;
    ensure!(
        url == expected
            || expected == REPOSITORY
                && matches!(
                    url.trim_end_matches('/'),
                    "https://github.com/qhozek/atarustia.git"
                        | "https://github.com/qhozek/atarustia"
                        | "git@github.com:qhozek/atarustia.git"
                ),
        "origin is not the atarustia repository; refusing to change update source"
    );
    Ok(())
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Commit {
    pub hash: String,
    pub subject: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Changes {
    pub commits: Vec<Commit>,
    pub total: u64,
    pub files: u64,
    pub plus: u64,
    pub minus: u64,
    pub date: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub branch: String,
    pub current: String,
    pub incoming: String,
    pub commits: String,
    pub diff: String,
    pub changes: Changes,
}
async fn git(root: &Path, args: &[&str]) -> Result<String> {
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = run(&mut command, root, Duration::from_secs(40)).await?;
    ensure!(
        output.0,
        "git {} failed: {}",
        args.first().copied().unwrap_or(""),
        format!("{}{}", output.1, output.2)
            .chars()
            .take(1500)
            .collect::<String>()
    );
    ensure!(
        output.1.len() < 256 * 1024,
        "git output exceeds the updater limit; refusing a partial report"
    );
    Ok(output.1.trim().into())
}
pub async fn check(root: &Path) -> Result<Report> {
    check_from(root, REPOSITORY).await
}
async fn check_from(root: &Path, origin: &str) -> Result<Report> {
    git(root, &["rev-parse", "--show-toplevel"]).await?;
    validate_origin_url(root, origin).await?;
    let branch = git(root, &["branch", "--show-current"]).await?;
    ensure!(
        !branch.is_empty() && !branch.starts_with('-'),
        "detached HEAD; switch to a tracked branch before updating"
    );
    git(root, &["check-ref-format", "--branch", &branch]).await?;
    git(root, &["fetch", "--quiet", "origin"]).await?;
    let current = git(root, &["rev-parse", "HEAD"]).await?;
    let incoming = git(
        root,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ],
    )
    .await?;
    let changes = changes(root, &current, &incoming).await?;
    let commits = changes
        .commits
        .iter()
        .map(|c| format!("{} {}", &c.hash[..7], c.subject))
        .collect::<Vec<_>>()
        .join("\n");
    let diff = git(root, &["diff", "--stat", &current, &incoming]).await?;
    Ok(Report {
        branch,
        current,
        incoming,
        commits,
        diff,
        changes,
    })
}
pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
pub async fn head(root: &Path) -> Result<String> {
    git(root, &["rev-parse", "HEAD"]).await
}
pub async fn verify_retry(root: &Path, expected: &str) -> Result<()> {
    ensure!(valid_hash(expected), "invalid retry commit");
    validate_origin(root).await?;
    ensure!(
        head(root).await? == expected,
        "checkout changed since dependency failure; review .update again"
    );
    ensure!(
        git(root, &["status", "--porcelain"]).await?.is_empty(),
        "checkout has local changes; refusing to retry"
    );
    Ok(())
}
pub async fn apply_reviewed(root: &Path, current: &str, expected: &str) -> Result<()> {
    ensure!(
        valid_hash(current) && head(root).await? == current,
        "checkout changed; review .update again"
    );
    apply_exact(root, expected, REPOSITORY, Some(current)).await
}
pub async fn changes(root: &Path, old: &str, new: &str) -> Result<Changes> {
    ensure!(
        valid_hash(old) && valid_hash(new),
        "invalid commit identity"
    );
    let span = format!("{old}..{new}");
    let log = git(root, &["log", &span, "--format=%H%x1f%s", "--max-count=15"]).await?;
    let commits = log
        .lines()
        .filter_map(|line| line.split_once('\x1f'))
        .filter(|(hash, _)| valid_hash(hash))
        .map(|(hash, subject)| Commit {
            hash: hash.into(),
            subject: subject.chars().take(300).collect(),
        })
        .collect();
    let total = git(root, &["rev-list", "--count", &span]).await?.parse()?;
    let stat = git(root, &["diff", "--numstat", old, new]).await?;
    let mut result = Changes {
        commits,
        total,
        date: git(root, &["show", "-s", "--format=%ct", new])
            .await?
            .parse()?,
        ..Default::default()
    };
    for line in stat.lines() {
        let mut parts = line.splitn(3, '\t');
        if let (Some(plus), Some(minus), Some(_)) = (parts.next(), parts.next(), parts.next()) {
            result.files += 1;
            result.plus += plus.parse::<u64>().unwrap_or(0);
            result.minus += minus.parse::<u64>().unwrap_or(0);
        }
    }
    Ok(result)
}

/// The reviewed identity is rechecked immediately before an exact fast-forward. No reset or pull.
pub async fn apply(root: &Path, expected: &str) -> Result<()> {
    apply_from(root, expected, REPOSITORY).await
}
async fn apply_from(root: &Path, expected: &str, origin: &str) -> Result<()> {
    apply_exact(root, expected, origin, None).await
}
async fn apply_exact(
    root: &Path,
    expected: &str,
    origin: &str,
    current: Option<&str>,
) -> Result<()> {
    ensure!(
        valid_hash(expected),
        "provide full incoming commit hash from .update"
    );
    let status = git(root, &["status", "--porcelain"]).await?;
    ensure!(
        status.is_empty(),
        "checkout has local changes; refusing to update"
    );
    let report = check_from(root, origin).await?;
    ensure!(
        report.incoming == expected,
        "upstream changed; review .update again"
    );
    ensure!(
        current.is_none_or(|current| current == report.current),
        "checkout changed; review .update again"
    );
    git(root, &["merge-base", "--is-ancestor", "HEAD", expected])
        .await
        .context("upstream diverged; refusing to reset local history")?;
    git(root, &["merge", "--ff-only", expected]).await?;
    // Source movement only; sync() must link the next binary before restart.
    Ok(())
}

/// Drain both pipes with bounded retained output; compiler verbosity cannot grow memory without bound.
async fn run(
    command: &mut tokio::process::Command,
    root: &Path,
    timeout: Duration,
) -> Result<(bool, String, String)> {
    use tokio::io::AsyncReadExt;
    command
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    ensure!(
        root.is_dir(),
        "process working directory does not exist: {}",
        root.display()
    );
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let mut child = command.spawn().with_context(|| {
        format!(
            "cannot start {program} in {}; check executable, PATH and permissions",
            root.display()
        )
    })?;
    #[cfg(windows)]
    let _job = crate::commands::WindowsJob::attach(&child)?;
    let _group = crate::commands::ProcessGroup(child.id());
    let out_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let err_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let read = |mut stream: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
                tail: std::sync::Arc<std::sync::Mutex<Vec<u8>>>| async move {
        let mut buffer = [0; 8192];
        loop {
            let count = stream.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            let mut bytes = tail.lock().unwrap();
            bytes.extend_from_slice(&buffer[..count]);
            if bytes.len() > 256 * 1024 {
                let excess = bytes.len() - 256 * 1024;
                bytes.drain(..excess);
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let stdout = child.stdout.take().context("stdout missing")?;
    let stderr = child.stderr.take().context("stderr missing")?;
    let task = async {
        let (_, _, status) = tokio::try_join!(
            read(Box::new(stdout), out_tail.clone()),
            read(Box::new(stderr), err_tail.clone()),
            async { Ok::<_, anyhow::Error>(child.wait().await?) }
        )?;
        Ok::<_, anyhow::Error>((
            status.success(),
            String::from_utf8_lossy(&out_tail.lock().unwrap()).to_string(),
            String::from_utf8_lossy(&err_tail.lock().unwrap()).to_string(),
        ))
    };
    // Keep process ownership inside the timeout so cancellation kills Cargo and its children as well.
    match tokio::time::timeout(timeout, task).await {
        Ok(result) => result,
        Err(_) => {
            let tail = format!(
                "{}{}",
                String::from_utf8_lossy(&out_tail.lock().unwrap()),
                String::from_utf8_lossy(&err_tail.lock().unwrap())
            );
            let tail = tail
                .chars()
                .rev()
                .take(4000)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>();
            anyhow::bail!(
                "update process timed out after {} seconds; process tree stopped. Last output:\n{}",
                timeout.as_secs_f64(),
                if tail.is_empty() {
                    "(no output)"
                } else {
                    &tail
                }
            );
        }
    }
}
pub async fn sync(root: &Path) -> Result<()> {
    ensure!(
        root.is_dir(),
        "update checkout directory does not exist: {}",
        root.display()
    );
    ensure!(
        root.join("Cargo.toml").is_file(),
        "update checkout has no Cargo.toml: {}",
        root.display()
    );
    let target = build_directory(root);
    let timeout_value = std::env::var("ATARUSTIA_BUILD_TIMEOUT_SECS").ok();
    let timeout = build_timeout(timeout_value.as_deref())?;
    let cargo = cargo_path()?;
    let mut command = tokio::process::Command::new(&cargo);
    // Services and direct executable restarts may omit ~/.cargo/bin from PATH.
    // Add the selected Cargo directory for rustup/rustc without changing the parent environment.
    if let Some(parent) = cargo.parent() {
        let mut paths = vec![parent.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command.env(
            "PATH",
            std::env::join_paths(paths).context("invalid build PATH")?,
        );
    }
    // Keep alternating final binaries, but let Cargo reuse the release dependencies.
    // Do not share intermediate hard links with a running Windows executable.
    #[cfg(unix)]
    if std::env::var_os("CARGO_BUILD_BUILD_DIR").is_none() {
        let cache = shared_cache(&target_root(root));
        tracing::info!(path = %cache.display(), "reusing Cargo build directory");
        command.env("CARGO_BUILD_BUILD_DIR", cache);
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("CARGO_BUILD_JOBS").is_none() && low_memory_linux() {
        command.env("CARGO_BUILD_JOBS", "1");
        tracing::info!("limiting Cargo to one job on a low-memory host");
    }
    // Check skips linking: do not stop a working account for an unlinked update.
    command
        .args([
            "build",
            "--release",
            "--locked",
            "--bin",
            "atarustia",
            "--target-dir",
        ])
        .arg(&target);
    if cfg!(feature = "python") {
        command.args(["--features", "python"]);
        if let Some(python) = std::env::var_os("ATARUSTIA_PYTHON").filter(|p| !p.is_empty()) {
            command.env("PYO3_PYTHON", python);
        }
    }
    let (success, output, errors) = run(&mut command, root, timeout)
        .await
        .map_err(|error| anyhow::anyhow!("Cargo build did not complete (target: {}; timeout: {} seconds; configure ATARUSTIA_BUILD_TIMEOUT_SECS in the service environment): {error:#}", target.display(), timeout.as_secs()))?;
    ensure!(success, "{output}{errors}");
    Ok(())
}
fn executable_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}
fn select_cargo(
    explicit: Option<std::path::PathBuf>,
    candidates: Vec<std::path::PathBuf>,
) -> Result<std::path::PathBuf> {
    if let Some(path) = explicit {
        ensure!(
            path.is_absolute() && path.is_file(),
            "CARGO must point to an existing absolute Cargo executable; fix CARGO in the service environment"
        );
        return Ok(path);
    }
    candidates.into_iter().find(|path| path.is_file()).context(
        "Cargo executable not found. Install Rust for the bot's service user, add Cargo to PATH, or set CARGO to its absolute path (usually $HOME/.cargo/bin/cargo). Restart the service after changing its environment",
    )
}
fn cargo_path() -> Result<std::path::PathBuf> {
    let name = executable_name("cargo");
    // Do not search the checkout/current directory for executables.
    let mut candidates: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|path| path.is_absolute())
            .map(|path| path.join(&name))
            .collect();
    if let Some(home) = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        candidates.push(home.join("bin").join(&name));
    }
    for variable in ["HOME", "USERPROFILE"] {
        if let Some(home) = std::env::var_os(variable)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            candidates.push(home.join(".cargo/bin").join(&name));
        }
    }
    // cargo run/build records the build tool path. It is only a fallback, and
    // only if it still exists on this machine after deployment.
    if let Some(path) = option_env!("CARGO")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        candidates.push(path);
    }
    select_cargo(
        std::env::var_os("CARGO")
            .filter(|p| !p.is_empty())
            .map(Into::into),
        candidates,
    )
}
/// Alternate build directories: Windows cannot overwrite the running executable.
pub fn build_directory(root: &Path) -> std::path::PathBuf {
    let current = std::env::current_exe().unwrap_or_default();
    alternate_directory(&target_root(root), &current)
}
fn target_root(root: &Path) -> std::path::PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").filter(|p| !p.is_empty()) {
        Some(path) => root.join(path),
        None => root.join("target"),
    }
}

#[cfg(unix)]
fn shared_cache(target: &Path) -> std::path::PathBuf {
    // Older versions built everything inside a slot. Keep using a warm cache
    // there when the original installation was a debug build.
    [
        target.to_owned(),
        target.join("atarustia-update-a"),
        target.join("atarustia-update-b"),
    ]
    .into_iter()
    .find(|dir| dir.join("release/atarustia").is_file() && dir.join("release/build").is_dir())
    .unwrap_or_else(|| target.to_owned())
}

#[cfg(target_os = "linux")]
fn low_memory_linux() -> bool {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let v2 = std::fs::read_to_string("/sys/fs/cgroup/memory.max").unwrap_or_default();
    let v1 =
        std::fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").unwrap_or_default();
    low_memory(&meminfo, [&v2, &v1])
}

#[cfg(any(test, target_os = "linux"))]
fn low_memory(meminfo: &str, limits: [&str; 2]) -> bool {
    let host = meminfo.lines().find_map(|line| {
        line.strip_prefix("MemTotal:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    });
    limits
        .into_iter()
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .chain(host)
        .any(|bytes| bytes > 0 && bytes <= 2 * 1024 * 1024 * 1024)
}
fn alternate_directory(target: &Path, current: &Path) -> std::path::PathBuf {
    let first = target.join("atarustia-update-a");
    if current.starts_with(&first) {
        target.join("atarustia-update-b")
    } else {
        first
    }
}
pub fn built_executable(root: &Path) -> std::path::PathBuf {
    build_directory(root)
        .join("release")
        .join(if cfg!(windows) {
            "atarustia.exe"
        } else {
            "atarustia"
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cold_build_deadline_is_configurable_and_bounded() {
        assert_eq!(build_timeout(None).unwrap(), Duration::from_secs(1800));
        assert_eq!(
            build_timeout(Some("3600")).unwrap(),
            Duration::from_secs(3600)
        );
        for value in ["", "0", "59", "86401", "-1", "never"] {
            assert!(build_timeout(Some(value)).is_err(), "{value}");
        }
    }
    #[tokio::test]
    async fn build_deadline_keeps_diagnostics_instead_of_only_elapsed_error() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let script = "echo Compiling fixture 1>&2 & ping -n 10 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let script = "echo Compiling fixture >&2; sleep 10";
        let error = run(&mut shell(script), dir.path(), Duration::from_millis(500))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("timed out after 0.5 seconds"));
        assert!(error.contains("Compiling fixture"));
        assert!(error.contains("process tree stopped"));
    }
    #[test]
    fn cargo_resolution_uses_existing_fallback_and_rejects_invalid_explicit_override() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let tool = dir.path().join(executable_name("cargo"));
        std::fs::write(&tool, b"synthetic executable path").unwrap();
        assert_eq!(
            select_cargo(None, vec![missing.clone(), tool.clone()]).unwrap(),
            tool
        );
        assert!(
            select_cargo(Some(missing), vec![tool.clone()])
                .unwrap_err()
                .to_string()
                .contains("CARGO")
        );
        assert!(select_cargo(Some("cargo".into()), vec![tool]).is_err());
        let error = select_cargo(None, vec![]).unwrap_err().to_string();
        assert!(error.contains("Cargo executable not found"));
        assert!(error.contains("service user"));
    }

    #[tokio::test]
    async fn missing_program_and_checkout_have_actionable_errors() {
        let dir = tempfile::tempdir().unwrap();
        let error = run(
            &mut tokio::process::Command::new(dir.path().join("nonexistent-cargo")),
            dir.path(),
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("cannot start"));
        let error = sync(&dir.path().join("missing-checkout"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("checkout directory does not exist")
        );
        let error = sync(dir.path()).await.unwrap_err();
        assert!(error.to_string().contains("no Cargo.toml"));
    }
    #[test]
    fn detect_low_memory_host_and_container_limits() {
        let small = "MemTotal:        1999999 kB\nMemFree:  100 kB";
        let large = "MemTotal:        8192000 kB\nMemFree:  100 kB";
        assert!(low_memory(small, ["max", ""]));
        assert!(low_memory(large, ["2147483648\n", ""]));
        assert!(low_memory(large, ["max", "1073741824"]));
        assert!(!low_memory(large, ["max", "9223372036854771712"]));
        assert!(!low_memory("", ["", ""]));
    }

    #[cfg(unix)]
    #[test]
    fn slots_share_the_installation_cache_or_reuse_a_legacy_build() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path();
        assert_eq!(shared_cache(target), target);
        let a = alternate_directory(target, &target.join("release/atarustia"));
        let b = alternate_directory(target, &a.join("release/atarustia"));
        std::fs::create_dir_all(a.join("release/build")).unwrap();
        assert_eq!(shared_cache(target), target);
        std::fs::write(a.join("release/atarustia"), b"fixture").unwrap();
        assert_eq!(shared_cache(target), a);
        std::fs::create_dir_all(b.join("release")).unwrap();
        std::fs::write(b.join("release/atarustia"), b"next").unwrap();
        assert_eq!(shared_cache(target), a);
        std::fs::create_dir_all(target.join("release/build")).unwrap();
        std::fs::write(target.join("release/atarustia"), b"initial").unwrap();
        assert_eq!(shared_cache(target), target);
    }

    #[test]
    fn update_build_never_overwrites_the_running_windows_executable() {
        let target = Path::new("target");
        let first = target.join("atarustia-update-a");
        let second = target.join("atarustia-update-b");
        assert_eq!(
            alternate_directory(target, &target.join("release/atarustia.exe")),
            first
        );
        assert_eq!(
            alternate_directory(target, &first.join("release/atarustia.exe")),
            second
        );
        assert_eq!(
            alternate_directory(target, &second.join("release/atarustia.exe")),
            first
        );
    }
    fn shell(script: &str) -> tokio::process::Command {
        #[cfg(windows)]
        {
            let mut c = tokio::process::Command::new("cmd");
            c.args(["/C", script]);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", script]);
            c
        }
    }
    #[tokio::test]
    async fn updater_process_separates_output_and_terminates_on_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let (success, out, err) = run(
            &mut shell("echo output & echo diagnostic 1>&2"),
            dir.path(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(success);
        assert!(out.contains("output"));
        assert!(err.contains("diagnostic"));
        assert!(!out.contains("diagnostic"));
        #[cfg(windows)]
        let script = "ping -n 10 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let script = "sleep 10";
        assert!(
            run(&mut shell(script), dir.path(), Duration::from_millis(100))
                .await
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
    struct Checkout {
        _dir: tempfile::TempDir,
        local: std::path::PathBuf,
        remote: std::path::PathBuf,
    }
    impl Checkout {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let remote = dir.path().join("remote");
            let local = dir.path().join("local");
            std::fs::create_dir(&remote).unwrap();
            git(&remote, &["init", "-b", "main"]).await.unwrap();
            git(&remote, &["config", "user.name", "Fixture"])
                .await
                .unwrap();
            git(
                &remote,
                &["config", "user.email", "fixture@example.invalid"],
            )
            .await
            .unwrap();
            git(&remote, &["config", "core.autocrlf", "false"])
                .await
                .unwrap();
            std::fs::write(remote.join("source"), "one\ntwo\n").unwrap();
            git(&remote, &["add", "."]).await.unwrap();
            git(&remote, &["commit", "-m", "initial"]).await.unwrap();
            git(
                dir.path(),
                &[
                    "clone",
                    "--config",
                    "core.autocrlf=false",
                    remote.to_str().unwrap(),
                    local.to_str().unwrap(),
                ],
            )
            .await
            .unwrap();
            git(&local, &["config", "core.autocrlf", "false"])
                .await
                .unwrap();
            Self {
                _dir: dir,
                local,
                remote,
            }
        }
        async fn next(&self) -> String {
            std::fs::write(self.remote.join("source"), "one\nthree\nfour\n").unwrap();
            git(&self.remote, &["add", "."]).await.unwrap();
            git(&self.remote, &["commit", "-m", "fix <unsafe> {branch}"])
                .await
                .unwrap();
            head(&self.remote).await.unwrap()
        }
    }
    #[tokio::test]
    async fn local_git_update_collects_original_stats_and_applies_exact_commit() {
        let f = Checkout::new().await;
        let old = head(&f.local).await.unwrap();
        let new = f.next().await;
        let report = check_from(&f.local, f.remote.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(report.current, old);
        assert_eq!(report.incoming, new);
        assert_eq!(report.branch, "main");
        assert_eq!(report.changes.total, 1);
        assert_eq!(report.changes.files, 1);
        assert_eq!(report.changes.plus, 2);
        assert_eq!(report.changes.minus, 1);
        assert!(report.changes.date > 0);
        assert_eq!(report.changes.commits[0].subject, "fix <unsafe> {branch}");
        let error = apply_exact(
            &f.local,
            &new,
            f.remote.to_str().unwrap(),
            Some(&"f".repeat(40)),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("checkout changed"));
        assert_eq!(head(&f.local).await.unwrap(), old);
        apply_from(&f.local, &new, f.remote.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(head(&f.local).await.unwrap(), new);
        assert_eq!(
            std::fs::read_to_string(f.local.join("source")).unwrap(),
            "one\nthree\nfour\n"
        );
    }
    #[tokio::test]
    async fn dirty_and_stale_checkout_never_discards_files_or_unreviewed_updates() {
        let f = Checkout::new().await;
        let old = head(&f.local).await.unwrap();
        let reviewed = f.next().await;
        std::fs::write(f.local.join("mine"), "keep").unwrap();
        assert!(
            apply_from(&f.local, &reviewed, f.remote.to_str().unwrap())
                .await
                .unwrap_err()
                .to_string()
                .contains("local changes")
        );
        assert_eq!(head(&f.local).await.unwrap(), old);
        assert_eq!(
            std::fs::read_to_string(f.local.join("mine")).unwrap(),
            "keep"
        );
        // Include the previously untracked file without deleting it.
        git(&f.local, &["add", "mine"]).await.unwrap();
        git(&f.local, &["config", "user.name", "Fixture"])
            .await
            .unwrap();
        git(
            &f.local,
            &["config", "user.email", "fixture@example.invalid"],
        )
        .await
        .unwrap();
        git(&f.local, &["commit", "-m", "local work"])
            .await
            .unwrap();
        assert!(
            apply_from(&f.local, &reviewed, f.remote.to_str().unwrap())
                .await
                .unwrap_err()
                .to_string()
                .contains("diverged")
        );
        assert_eq!(
            std::fs::read_to_string(f.local.join("mine")).unwrap(),
            "keep"
        );
        std::fs::write(f.remote.join("newer"), "not reviewed").unwrap();
        git(&f.remote, &["add", "."]).await.unwrap();
        git(&f.remote, &["commit", "-m", "newer remote"])
            .await
            .unwrap();
        assert!(
            apply_from(&f.local, &reviewed, f.remote.to_str().unwrap())
                .await
                .unwrap_err()
                .to_string()
                .contains("upstream changed")
        );
    }
    #[tokio::test]
    async fn history_limit_retains_total_and_binary_files_count() {
        let f = Checkout::new().await;
        let old = head(&f.remote).await.unwrap();
        for i in 0..17 {
            std::fs::write(f.remote.join("binary"), [0, i]).unwrap();
            git(&f.remote, &["add", "."]).await.unwrap();
            git(&f.remote, &["commit", "-m", &format!("change {i}")])
                .await
                .unwrap();
        }
        let value = changes(&f.remote, &old, &head(&f.remote).await.unwrap())
            .await
            .unwrap();
        assert_eq!(value.total, 17);
        assert_eq!(value.commits.len(), 15);
        assert_eq!(value.files, 1);
        assert_eq!(value.plus, 0);
        assert_eq!(value.minus, 0);
    }
    #[tokio::test]
    async fn dependency_failure_does_not_require_telegram_or_restart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname='atarustia'\nversion='0.0.0'\nedition='2024'\n[features]\npython=[]\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Cargo.lock"),
            "version = 4\n[[package]]\nname = 'atarustia'\nversion = '0.0.0'\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() { syntax error }").unwrap();
        let error = sync(dir.path()).await.unwrap_err().to_string();
        assert!(error.contains("error"));
        assert!(dir.path().join("src/main.rs").is_file());
        assert!(
            !dir.path()
                .join("target/release")
                .join(executable_name("atarustia"))
                .exists()
        );
    }
    #[tokio::test]
    async fn linker_failure_is_reported_before_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname='atarustia'\nversion='0.0.0'\nedition='2024'\n[features]\npython=[]\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Cargo.lock"),
            "version = 4\n[[package]]\nname = 'atarustia'\nversion = '0.0.0'\n",
        )
        .unwrap();
        // Type-checks, but deliberately cannot link. cargo check used to accept this.
        std::fs::write(dir.path().join("src/main.rs"),
            "unsafe extern \"C\" { fn atarustia_missing_link_symbol(); }\nfn main() { unsafe { atarustia_missing_link_symbol(); } }\n").unwrap();
        assert!(sync(dir.path()).await.is_err());
    }
    #[tokio::test]
    async fn wrong_origin_is_rejected_before_fetch() {
        let d = tempfile::tempdir().unwrap();
        git(d.path(), &["init", "-b", "main"]).await.unwrap();
        git(
            d.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/not-this-project.git",
            ],
        )
        .await
        .unwrap();
        let error = check(d.path()).await.err().unwrap().to_string();
        assert!(error.contains("origin is not"));
    }
    #[tokio::test]
    async fn never_resets_an_unversioned_directory() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("mine"), "keep").unwrap();
        assert!(apply(d.path(), &"0".repeat(40)).await.is_err());
        assert_eq!(
            std::fs::read_to_string(d.path().join("mine")).unwrap(),
            "keep"
        );
    }
}
