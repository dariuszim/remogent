//! Everything that differs between Linux/macOS and Windows.
use crate::lang::t;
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

/// A click in a Windows console starts selecting text, which freezes everything we print, and so the whole session.
pub fn ignore_clicks() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
            fn GetConsoleMode(handle: *mut std::ffi::c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
        }
        const STD_INPUT: u32 = -10i32 as u32;
        const QUICK_EDIT: u32 = 0x40;
        const EXTENDED_FLAGS: u32 = 0x80;
        unsafe {
            let (handle, mut mode) = (GetStdHandle(STD_INPUT), 0);
            if GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode & !QUICK_EDIT | EXTENDED_FLAGS);
            }
        }
    }
}

/// No console window popping up for a helper program; our own process may not have one to share.
fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

#[cfg(windows)]
fn cmd() -> Command {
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
    name.unwrap_or_else(|| "computer".into()).trim().split('.').next().unwrap_or("computer").to_lowercase()
}

pub fn os() -> String {
    let pretty = fs::read_to_string("/etc/os-release").ok().and_then(|s| {
        s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
    });
    format!("{} {}", pretty.unwrap_or_else(|| env::consts::OS.into()), env::consts::ARCH)
}

/// Keys and settings. For root/admin this must not be writable by ordinary users.
pub fn data_dir() -> PathBuf {
    if let Some(d) = env::var_os("LATCHBELL_HOME") {
        return d.into();
    }
    #[cfg(unix)]
    return if elevated() { "/etc/latchbell".into() } else { home().join(".config/latchbell") };
    // Not %ProgramFiles%: an elevated process inherits variables the unprivileged user can set.
    #[cfg(windows)]
    return if elevated() {
        system32("").ancestors().last().unwrap().join("Program Files\\Latchbell")
    } else {
        user_dir()
    };
}

#[cfg(windows)]
fn user_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("Latchbell")
}

fn make_data_dir() -> Result<PathBuf> {
    let d = data_dir();
    fs::create_dir_all(&d).with_context(|| tr!("cannot create {}", "nie mogę utworzyć {}", d.display()))?;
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
        return s.trim().parse().ok().with_context(|| tr!("damaged file {name}", "uszkodzony plik {name}"));
    }
    let k = SecretKey::generate();
    let hex: String = k.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    write_private(name, &hex)?;
    Ok(k)
}

pub fn run(cmd: &mut Command) -> Result<()> {
    quiet(cmd);
    let out = cmd.output().with_context(|| tr!("cannot start {:?}", "nie mogę uruchomić {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!("{:?}: {}", cmd.get_program(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).trim());
    }
    Ok(())
}

pub fn has(program: &str) -> bool {
    env::var_os("PATH").is_some_and(|p| env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Restarts this program as root/administrator. Only returns on failure (or, on Windows, once the new window is up).
pub fn relaunch_elevated(#[cfg_attr(unix, allow(unused))] args: &str) -> Result<()> {
    let exe = env::current_exe()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = if has("sudo") {
            Command::new("sudo").arg("--").arg(&exe).exec()
        } else {
            let quoted = format!("'{}'", exe.display().to_string().replace('\'', "'\\''"));
            Command::new("su").env_remove("SSL_CERT_FILE").env_remove("SSL_CERT_DIR").args(["-c", &quoted, "root"]).exec()
        };
        Err(err.into())
    }
    #[cfg(windows)]
    {
        // Straight from this process, so that the consent dialog opens in front.
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let wide = |s: &std::ffi::OsStr| std::os::windows::ffi::OsStrExt::encode_wide(s).chain([0]).collect::<Vec<u16>>();
        let (verb, file, args) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(args.as_ref()));
        let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
        if r as usize > 32 { Ok(()) } else { bail!(t("administrator rights were not granted", "nie uzyskano uprawnień administratora")) }
    }
}

#[cfg(windows)]
fn powershell(script: &str) -> Result<()> {
    // Only Windows' own modules: an ordinary user's Documents folder comes first otherwise, also for an administrator's process.
    let script = format!("$env:PSModulePath=$PSHOME+'\\Modules'; $ErrorActionPreference='Stop'; {script}");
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
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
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
        let _ = quiet(Command::new(system32("taskkill.exe")).args(["/T", "/F", "/PID", &pid.to_string()])).output();
    }
}

// --- installation ------------------------------------------------------------

pub fn installed_exe() -> PathBuf {
    match (cfg!(windows), elevated()) {
        (true, _) => data_dir().join("latchbell.exe"),
        (false, true) => "/usr/local/bin/latchbell".into(),
        (false, false) => home().join(".local/bin/latchbell"),
    }
}

/// Copies this program to a permanent place.
pub fn install_exe() -> Result<PathBuf> {
    let (from, to) = (env::current_exe()?, installed_exe());
    if from != to {
        // An old file from Downloads must not undo an update.
        let installed = Command::new(&to).arg("--version").output().ok()
            .and_then(|o| crate::update::parse(String::from_utf8_lossy(&o.stdout).trim().strip_prefix("latchbell ")?));
        if installed > crate::update::parse(crate::update::VERSION) {
            return Ok(to);
        }
        make_data_dir()?;
        fs::create_dir_all(to.parent().unwrap())?;
        replace_exe(&to, &fs::read(from)?)?;
    }
    Ok(to)
}

/// Swaps a program file in one step, also while it is running.
pub fn replace_exe(to: &Path, data: &[u8]) -> Result<()> {
    let tmp = to.with_extension("new");
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true); // never through a link somebody left there
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o755);
    let mut f = o.open(&tmp)?;
    std::io::Write::write_all(&mut f, data)?;
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    f.sync_all()?;
    drop(f);
    // Windows refuses to replace a running .exe, but lets it be renamed. Older copies may still be running too.
    if cfg!(windows) && to.exists() {
        let free = |p: &PathBuf| {
            let _ = fs::remove_file(p);
            !p.exists()
        };
        let old = (0..100).map(|i| to.with_extension(format!("old{i}"))).find(free).context(t("too many old copies of the program", "za dużo starych kopii programu"))?;
        fs::rename(to, &old)?;
        if let Err(e) = fs::rename(&tmp, to) {
            fs::rename(&old, to)?;
            return Err(e.into());
        }
    } else {
        fs::rename(tmp, to)?;
    }
    Ok(())
}

/// Changes when the installed program is replaced.
pub fn exe_stamp() -> Option<(u64, std::time::SystemTime)> {
    let m = fs::metadata(installed_exe()).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Continues as the newly installed version of the service. Only returns on failure.
pub fn restart_service() -> Result<()> {
    let mut c = Command::new(installed_exe());
    c.arg("service");
    #[cfg(unix)]
    return Err(std::os::unix::process::CommandExt::exec(&mut c).into());
    // Stay as the parent, so that the scheduled task still counts as running and can be stopped.
    #[cfg(windows)]
    loop {
        match c.status() {
            Ok(s) => std::process::exit(s.code().unwrap_or(1)),
            Err(_) => std::thread::sleep(std::time::Duration::from_secs(5)), // e.g. an antivirus still scanning the new file
        }
    }
}

#[cfg(unix)]
const UNIT: &str = "latchbell.service";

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
        bail!(t("permanent access works on Windows and on Linux with systemd", "stały dostęp działa na Windowsie i na Linuksie z systemd"));
    }
    if env::var_os("LATCHBELL_HOME").is_some() {
        bail!(t("unset LATCHBELL_HOME: the service will not see it, and as administrator it would be unsafe", "usuń zmienną LATCHBELL_HOME: usługa jej nie zobaczy, a jako administrator byłaby niebezpieczna"));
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
    if elevated() { system32("Tasks\\Latchbell") } else { startup_file() }
}

/// Also true after a half-failed uninstall, so that it can be repeated.
pub fn service_installed() -> bool {
    data_dir().join("allowed").exists() || autostart().exists()
}

/// Whether permanent access is on at the administrator's level. An ordinary user may not look inside that folder,
/// but being refused also is an answer.
#[cfg(windows)]
pub fn admin_care() -> bool {
    let admin = system32("").ancestors().last().unwrap().join("Program Files\\Latchbell\\allowed");
    fs::metadata(admin).map_or_else(|e| e.kind() == std::io::ErrorKind::PermissionDenied, |_| true)
}

/// Whether permanent access is on at any level.
#[cfg(windows)]
pub fn care_enabled() -> bool {
    service_installed() || startup_file().exists() || user_dir().join("allowed").exists() || admin_care()
}

/// Ends permanent access at every level this process can reach; `care_enabled` tells if administrator rights are still needed.
#[cfg(windows)]
pub fn care_off() -> Result<()> {
    let r = if service_installed() { uninstall_service() } else { Ok(()) };
    if elevated() {
        // Without this file the service running in the user's session lets nobody in.
        for p in [user_dir().join("allowed"), startup_file()] {
            if p.exists() {
                fs::remove_file(&p).with_context(|| p.display().to_string())?;
            }
        }
    }
    r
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
            "[Unit]\nDescription=Latchbell: permanent access for a paired agent\n\n\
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
        say!("Note: access works only while you are logged in (enable-linger failed).", "Uwaga: dostęp działa tylko, gdy jesteś zalogowany (enable-linger się nie powiódł).");
    }
    Ok(())
}

#[cfg(windows)]
pub fn install_service() -> Result<()> {
    // Pairing again: stop the running service first, or two would share one identity. `latchbell mcp` stays.
    if elevated() && autostart().exists() {
        powershell("Stop-ScheduledTask -TaskName Latchbell -ErrorAction SilentlyContinue")?;
    }
    powershell(&format!(
        "Get-CimInstance Win32_Process -Filter \"Name='latchbell.exe'\" | \
         Where-Object {{ $_.CommandLine -and $_.CommandLine.Contains({}) -and $_.CommandLine.TrimEnd().EndsWith(' service') }} | \
         ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}",
        ps_quote(&installed_exe())
    ))?;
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
        fs::write(&startup, "@start \"Latchbell\" /min \"%LOCALAPPDATA%\\Latchbell\\latchbell.exe\" service\r\n")?; // ASCII: cmd reads it in the OEM code page
        // No pipes: the service would inherit them and we would wait for it forever.
        let null = std::process::Stdio::null;
        let ok = cmd().arg("/c").arg(&startup).stdin(null()).stdout(null()).stderr(null()).status()?.success();
        return if ok { Ok(()) } else { bail!(tr!("could not start {}", "nie udało się uruchomić {}", startup.display())) };
    };
    powershell(&format!(
        "$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries \
             -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1); \
         Register-ScheduledTask -Force -TaskName Latchbell -Settings $s -Principal ({principal}) \
             -Trigger ({trigger}) -Action ({action}) | Out-Null; \
         Start-ScheduledTask -TaskName Latchbell"
    ))
}

#[cfg(windows)]
fn startup_file() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
        .join("Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Latchbell.cmd")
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
            steps.push(powershell("Stop-ScheduledTask -TaskName Latchbell; Unregister-ScheduledTask -TaskName Latchbell -Confirm:$false"));
        }
    } else {
        steps.push(gone(startup_file()));
        let me = std::process::id();
        steps.push(powershell(&format!(
            "Get-Process latchbell -ErrorAction SilentlyContinue | Where-Object {{ $_.Id -ne {me} -and $_.Path -eq {} }} | Stop-Process -Force",
            ps_quote(&installed_exe())
        )));
    }
    steps.into_iter().collect()
}
