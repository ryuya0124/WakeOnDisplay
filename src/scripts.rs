use crate::paths;
use anyhow::{Context, Result};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);
const COOLDOWN: Duration = Duration::from_secs(30);
static IS_EXECUTING: AtomicBool = AtomicBool::new(false);
static LAST_EXECUTED_AT: Mutex<Option<Instant>> = Mutex::new(None);

struct ExecutionGuard;

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        IS_EXECUTING.store(false, Ordering::Release);
    }
}

pub fn start() {
    if IS_EXECUTING.swap(true, Ordering::AcqRel) {
        return;
    }
    let guard = ExecutionGuard;
    let mut previous = LAST_EXECUTED_AT
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if previous.is_some_and(|time| time.elapsed() < COOLDOWN) {
        return;
    }
    let result = std::thread::Builder::new()
        .name("startup-scripts".into())
        .spawn(move || {
            let _guard = guard;
            execute_startup_scripts();
        });
    match result {
        Ok(_) => *previous = Some(Instant::now()),
        Err(error) => tracing::error!(%error,"スクリプト実行スレッドを開始できません"),
    }
}

fn execute_startup_scripts() {
    if is_elevated() {
        tracing::warn!("root/管理者権限ではユーザースクリプトを実行しません");
        return;
    }

    if let Err(error) = execute_all() {
        tracing::error!(%error, "スクリプトの実行に失敗しました");
    }
}

fn execute_all() -> Result<()> {
    let directory = paths::ensure_startup_scripts_dir()?;
    for script in script_paths(&directory)? {
        if let Err(error) = run_script(&script, SCRIPT_TIMEOUT) {
            tracing::warn!(path = %script.display(), %error, "スクリプトが失敗しました");
        }
    }
    Ok(())
}

fn script_paths(directory: &Path) -> Result<Vec<PathBuf>> {
    let canonical_directory = fs::canonicalize(directory)?;

    let mut scripts = Vec::new();

    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let canonical = fs::canonicalize(entry.path())?;
        if canonical.parent() == Some(canonical_directory.as_path())
            && command_for(&canonical).is_some()
        {
            scripts.push(canonical);
        }
    }
    scripts.sort();
    Ok(scripts)
}

fn run_script(path: &Path, timeout: Duration) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_file() || fs::canonicalize(path)? != path {
        anyhow::bail!("スクリプトのパスが変更されました");
    }
    let (program, args) = command_for(path).context("未対応のスクリプト形式です")?;
    tracing::info!(path = %path.display(), "スクリプトを実行します");

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let stdout = read_stream(child.stdout.take());
    let stderr = read_stream(child.stderr.take());
    let status = wait_with_timeout(&mut child, timeout)?;
    // A background program may inherit a pipe after its parent has exited.
    let drain = Duration::from_millis(250);
    let stdout = stdout.recv_timeout(drain).unwrap_or_default();
    let stderr = stderr.recv_timeout(drain).unwrap_or_default();
    log_output(path, status, &stdout, &stderr);
    Ok(())
}

fn read_stream(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            let _ = stream.by_ref().take(16 * 1024).read_to_end(&mut bytes);
            let _ = sender.send(bytes);
            // Discard excess output while keeping the pipe draining.
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
        }
    });
    receiver
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if started.elapsed() >= timeout {
            tracing::warn!(pid = child.id(), "スクリプトをタイムアウトで終了します");
            terminate_process_tree(child)?;
            return child.wait().context("終了したスクリプトを回収できません");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn terminate_process_tree(child: &mut Child) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill.exe")
            .creation_flags(0x0800_0000)
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: this child started a new process group and is still unreaped.
        // Its pid cannot be reused for an unrelated group until wait().
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
    }
    if child.try_wait()?.is_none() {
        child.kill().context("スクリプトを終了できません")?;
    }
    Ok(())
}

fn log_output(path: &Path, status: ExitStatus, stdout: &[u8], stderr: &[u8]) {
    let name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("unknown"))
        .to_string_lossy();
    if !stdout.is_empty() {
        tracing::info!(script = %name, output = %String::from_utf8_lossy(stdout).trim(), "stdout");
    }
    if !stderr.is_empty() {
        tracing::warn!(script = %name, output = %String::from_utf8_lossy(stderr).trim(), "stderr");
    }
    if status.success() {
        tracing::info!(script = %name, "スクリプトが完了しました");
    } else {
        tracing::warn!(script = %name, code = ?status.code(), "スクリプトが異常終了しました");
    }
}

fn command_for(path: &Path) -> Option<(&'static str, Vec<String>)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let path = path.to_string_lossy().into_owned();

    #[cfg(target_os = "windows")]
    match extension.as_str() {
        "ps1" => Some((
            "powershell.exe",
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-NoLogo".into(),
                "-WindowStyle".into(),
                "Hidden".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                path,
            ],
        )),
        "bat" | "cmd" => Some(("cmd.exe", vec!["/d".into(), "/c".into(), path])),
        _ => None,
    }

    #[cfg(target_os = "macos")]
    match extension.as_str() {
        "sh" => Some(("/bin/bash", vec![path])),
        "applescript" | "scpt" => Some(("/usr/bin/osascript", vec![path])),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn is_elevated() -> bool {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` is a valid writable out-parameter and the pseudo-handle is
    // valid for the duration of this call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return true;
    }

    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned_size = 0;
    // SAFETY: the output buffer points to a correctly sized TOKEN_ELEVATION and
    // the process token remains open until after the query completes.
    let queried = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned_size,
        )
    } != 0;
    // SAFETY: `token` was returned by OpenProcessToken and is closed exactly once.
    unsafe { CloseHandle(token) };

    !queried || elevation.TokenIsElevated != 0
}

#[cfg(target_os = "macos")]
fn is_elevated() -> bool {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_bounded() {
        let data = read_stream(Some(std::io::Cursor::new(vec![42; 1024 * 1024])))
            .recv()
            .unwrap();
        assert_eq!(data.len(), 16 * 1024);
    }

    #[test]
    fn selects_only_supported_files_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let ext = if cfg!(windows) { "cmd" } else { "sh" };
        for stem in ["02", "01", ".hidden"] {
            fs::write(dir.path().join(format!("{stem}.{ext}")), "").unwrap();
        }
        fs::write(dir.path().join("ignore.txt"), "").unwrap();
        #[cfg(target_os = "macos")]
        std::os::unix::fs::symlink(dir.path().join("01.sh"), dir.path().join("03.sh")).unwrap();
        let paths = script_paths(dir.path()).unwrap();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].file_stem().unwrap(), "01");
        assert_eq!(paths[1].file_stem().unwrap(), "02");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn timeout_does_not_wait_for_grandchild_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wait.sh");
        fs::write(&path, "sleep 10 & wait").unwrap();
        let now = Instant::now();
        run_script(&path.canonicalize().unwrap(), Duration::from_millis(200)).unwrap();
        assert!(now.elapsed() < Duration::from_secs(3));
    }
}
