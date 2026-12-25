//! Everything that differs between Linux/macOS and Windows.
use anyhow::{Context, Result, bail};
use iroh::SecretKey;
use std::{env, fs, path::{Path, PathBuf}, process::Command};

pub fn home() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(var).map(PathBuf::from).unwrap_or_else(env::temp_dir)
}

#[cfg(unix)]
pub fn elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}
#[cfg(windows)]
pub fn elevated() -> bool {
    is_elevated::is_elevated()
}

pub fn user() -> String {
    if cfg!(unix) && elevated() {
        return "root".into();
    }
    env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_else(|_| "?".into())
}

/// Full path of a Windows tool: a bare name would first be looked up next to our .exe, i.e. in Downloads.
#[cfg(windows)]
fn system32(program: &str) -> PathBuf {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
    }
    let mut buf = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    assert!(n > 0 && n < buf.len(), "no system directory");
    PathBuf::from(String::from_utf16_lossy(&buf[..n])).join(program)
}

#[cfg(windows)]
pub fn cmd() -> Command {
    Command::new(system32("cmd.exe"))
}

#[cfg(windows)]
const POWERSHELL: &str = "WindowsPowerShell\\v1.0\\powershell.exe";

/// A PowerShell string literal. PowerShell also accepts typographic quotes as delimiters.
#[cfg(windows)]
fn ps_quote(p: &Path) -> String {
    let doubled: String = p.display().to_string().chars()
        .flat_map(|c| std::iter::repeat_n(c, if "'‘’‚‛".contains(c) { 2 } else { 1 })).collect();
    format!("'{doubled}'")
}

pub fn hostname() -> String {
    #[cfg(windows)]
    let out = env::var("COMPUTERNAME").ok();
    #[cfg(unix)]
    let out = Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let name = out.filter(|s| !s.is_empty()).or_else(|| fs::read_to_string("/etc/hostname").ok());
    name.unwrap_or_else(|| "komputer".into()).trim().split('.').next().unwrap_or("komputer").to_lowercase()
}

pub fn os() -> String {
    let pretty = fs::read_to_string("/etc/os-release").ok().and_then(|s| {
        s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
    });
    format!("{} {}", pretty.unwrap_or_else(|| env::consts::OS.into()), env::consts::ARCH)
}

/// Keys and settings. For root/admin this must not be writable by ordinary users.
pub fn data_dir() -> PathBuf {
    if let Some(d) = env::var_os("REMOGENT_HOME") {
        return d.into();
    }
    #[cfg(unix)]
    return if elevated() { "/etc/remogent".into() } else { home().join(".config/remogent") };
    // Not %ProgramFiles%: an elevated process inherits variables the unprivileged user can set.
    #[cfg(windows)]
    return if elevated() {
        system32("").ancestors().last().unwrap().join("Program Files\\Remogent")
    } else {
        env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("Remogent")
    };
}

fn make_data_dir() -> Result<PathBuf> {
    let d = data_dir();
    fs::create_dir_all(&d).with_context(|| format!("nie mogę utworzyć {}", d.display()))?;
    #[cfg(unix)]
    fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    #[cfg(windows)]
    if elevated() {
        // SYSTEM and Administrators only: the service key lives here.
        run(Command::new(system32("icacls.exe")).arg(&d).args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"]))?;
    }
    Ok(d)
}

pub fn write_private(name: &str, data: &str) -> Result<()> {
    let (path, tmp) = (make_data_dir()?.join(name), data_dir().join(format!("{name}.tmp")));
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(&tmp)?, data.as_bytes())?;
    fs::rename(tmp, path)?;
    Ok(())
}

/// Loads a long-lived key, creating it on first use.
pub fn key(name: &str) -> Result<SecretKey> {
    if let Ok(s) = fs::read_to_string(data_dir().join(name)) {
        return s.trim().parse().ok().with_context(|| format!("uszkodzony plik {name}"));
    }
    let k = SecretKey::generate();
    let hex: String = k.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    write_private(name, &hex)?;
    Ok(k)
}

pub fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd.output().with_context(|| format!("nie mogę uruchomić {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!("{:?}: {}", cmd.get_program(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).trim());
    }
    Ok(())
}

#[cfg(unix)]
pub fn has(program: &str) -> bool {
    env::var_os("PATH").is_some_and(|p| env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Restarts this program as root/administrator. Only returns on failure (or, on Windows, once the new window is up).
pub fn relaunch_elevated() -> Result<()> {
    let exe = env::current_exe()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = if has("sudo") {
            Command::new("sudo").arg("--").arg(&exe).exec()
        } else {
            let quoted = format!("'{}'", exe.display().to_string().replace('\'', "'\\''"));
            Command::new("su").args(["-c", &quoted, "root"]).exec()
        };
        Err(err.into())
    }
    #[cfg(windows)]
    {
        powershell(&format!("Start-Process -Verb RunAs -FilePath {}", ps_quote(&exe)))
    }
}

#[cfg(windows)]
fn powershell(script: &str) -> Result<()> {
    let script = format!("$ErrorActionPreference='Stop'; {script}");
    run(Command::new(system32(POWERSHELL)).args(["-NoProfile", "-NonInteractive", "-Command", &script]))
}

// --- commands for the agent --------------------------------------------------

pub const SHELL: &str = if cfg!(windows) { "PowerShell" } else { "bash (sh if bash is missing)" };

pub fn shell(command: &str) -> tokio::process::Command {
    let mut c;
    #[cfg(unix)]
    {
        c = tokio::process::Command::new(if has("bash") { "bash" } else { "sh" });
        c.arg("-c").arg(command).process_group(0);
    }
    #[cfg(windows)]
    {
        c = tokio::process::Command::new(system32(POWERSHELL));
        // UTF-8 output, no progress noise, and a meaningful exit code.
        let script = format!(
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'; $LASTEXITCODE=0\n\
             {command}\n$ok=$?; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; if (-not $ok) {{ exit 1 }}"
        );
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
    }
    c.current_dir(home());
    c
}

/// Kills a command with everything it started, unless disarmed by a normal finish.
pub struct Tree(pub Option<u32>);
impl Drop for Tree {
    fn drop(&mut self) {
        let Some(pid) = self.0 else { return };
        #[cfg(unix)]
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        #[cfg(windows)]
        let _ = Command::new(system32("taskkill.exe")).args(["/T", "/F", "/PID", &pid.to_string()]).output();
    }
}

// --- installation ------------------------------------------------------------

fn installed_exe() -> PathBuf {
    match (cfg!(windows), elevated()) {
        (true, _) => data_dir().join("remogent.exe"),
        (false, true) => "/usr/local/bin/remogent".into(),
        (false, false) => home().join(".local/bin/remogent"),
    }
}

/// Copies this program to a permanent place.
pub fn install_exe() -> Result<PathBuf> {
    let (from, to) = (env::current_exe()?, installed_exe());
    if from != to {
        make_data_dir()?;
        fs::create_dir_all(to.parent().unwrap())?;
        let tmp = to.with_extension("new");
        fs::copy(from, &tmp)?;
        // Windows refuses to replace a running .exe, but lets it be renamed.
        if cfg!(windows) && to.exists() {
            let old = to.with_extension("old");
            let _ = fs::remove_file(&old);
            fs::rename(&to, &old)?;
        }
        fs::rename(tmp, &to)?;
    }
    Ok(to)
}

#[cfg(unix)]
const UNIT: &str = "remogent.service";

#[cfg(unix)]
fn systemctl(args: &[&str]) -> Result<()> {
    let mut c = Command::new("systemctl");
    if !elevated() {
        c.arg("--user");
    }
    run(c.args(args))
}

#[cfg(unix)]
fn unit_path() -> PathBuf {
    if elevated() { Path::new("/etc/systemd/system").join(UNIT) } else { home().join(".config/systemd/user").join(UNIT) }
}

pub fn service_supported() -> Result<()> {
    if cfg!(target_os = "macos") || (cfg!(unix) && !Path::new("/run/systemd/system").exists()) {
        bail!("stały dostęp działa na Windowsie i na Linuksie z systemd");
    }
    if env::var_os("REMOGENT_HOME").is_some() {
        bail!("usuń zmienną REMOGENT_HOME: usługa jej nie zobaczy, a jako administrator byłaby niebezpieczna");
    }
    Ok(())
}

/// What makes the service start by itself.
#[cfg(unix)]
fn autostart() -> PathBuf {
    unit_path()
}
#[cfg(windows)]
fn autostart() -> PathBuf {
    if elevated() { system32("Tasks\\Remogent") } else { startup_file() }
}

/// Also true after a half-failed uninstall, so that it can be repeated.
pub fn service_installed() -> bool {
    data_dir().join("allowed").exists() || autostart().exists()
}

#[cfg(unix)]
pub fn install_service() -> Result<()> {
    let exe = install_exe()?;
    let path = unit_path();
    fs::create_dir_all(path.parent().unwrap())?;
    let target = if elevated() { "multi-user.target" } else { "default.target" };
    fs::write(
        &path,
        format!(
            "[Unit]\nDescription=Remogent: stały dostęp dla sparowanego agenta\n\n\
             [Service]\nExecStart=\"{}\" service\nEnvironment=\"HOME={}\"\nRestart=always\nRestartSec=5\n\n\
             [Install]\nWantedBy={target}\n",
            exe.display(),
            home().display()
        ),
    )?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT])?;
    systemctl(&["restart", UNIT])?;
    if !elevated() && run(Command::new("loginctl").arg("enable-linger")).is_err() {
        println!("Uwaga: dostęp działa tylko, gdy jesteś zalogowany (enable-linger się nie powiódł).");
    }
    Ok(())
}

#[cfg(windows)]
pub fn install_service() -> Result<()> {
    let exe = ps_quote(&install_exe()?);
    // Admin: runs as SYSTEM from boot. User: runs in the user's own session, in a minimised window.
    let (principal, trigger, action) = if elevated() {
        (
            "New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -LogonType ServiceAccount -RunLevel Highest",
            "New-ScheduledTaskTrigger -AtStartup",
            format!("New-ScheduledTaskAction -Execute {exe} -Argument service"),
        )
    } else {
        let startup = startup_file();
        fs::write(&startup, "@start \"Remogent\" /min \"%LOCALAPPDATA%\\Remogent\\remogent.exe\" service\r\n")?; // ASCII: cmd reads it in the OEM code page
        // No pipes: the service would inherit them and we would wait for it forever.
        let null = std::process::Stdio::null;
        let ok = cmd().arg("/c").arg(&startup).stdin(null()).stdout(null()).stderr(null()).status()?.success();
        return if ok { Ok(()) } else { bail!("nie udało się uruchomić {}", startup.display()) };
    };
    powershell(&format!(
        "$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries \
             -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1); \
         Stop-ScheduledTask -TaskName Remogent -ErrorAction SilentlyContinue; \
         Register-ScheduledTask -Force -TaskName Remogent -Settings $s -Principal ({principal}) \
             -Trigger ({trigger}) -Action ({action}) | Out-Null; \
         Start-ScheduledTask -TaskName Remogent"
    ))
}

#[cfg(windows)]
fn startup_file() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
        .join("Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Remogent.cmd")
}

/// Removes permanent access. The agent-side identity, if any, stays.
pub fn uninstall_service() -> Result<()> {
    let gone = |p: PathBuf| if p.exists() { fs::remove_file(&p).with_context(|| p.display().to_string()) } else { Ok(()) };
    // Revoke first: the running service notices within a second, disconnects the agent and stops its commands.
    let mut steps = vec![gone(data_dir().join("allowed")), gone(data_dir().join("host.key"))];
    std::thread::sleep(std::time::Duration::from_secs(2));
    // Try everything, then report the first failure.
    #[cfg(unix)]
    if unit_path().exists() {
        steps.push(systemctl(&["disable", "--now", UNIT]));
        steps.push(gone(unit_path()));
        steps.push(systemctl(&["daemon-reload"]));
    }
    #[cfg(windows)]
    if elevated() {
        if autostart().exists() {
            steps.push(powershell("Stop-ScheduledTask -TaskName Remogent; Unregister-ScheduledTask -TaskName Remogent -Confirm:$false"));
        }
    } else {
        steps.push(gone(startup_file()));
        let me = std::process::id();
        steps.push(powershell(&format!(
            "Get-Process remogent -ErrorAction SilentlyContinue | Where-Object {{ $_.Id -ne {me} -and $_.Path -eq {} }} | Stop-Process -Force",
            ps_quote(&installed_exe())
        )));
    }
    steps.into_iter().collect()
}
