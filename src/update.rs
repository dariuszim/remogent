//! Replaces this program with the newest GitHub release.
use crate::{lang::t, sys};
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{env, fs, time::Duration};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
// Fixed on purpose: an administrator's process may inherit variables that an ordinary user has set.
const REPO: &str = "https://github.com/dariuszim/latchbell";

pub fn parse(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = v.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn client(repo: &str) -> Result<reqwest::Client> {
    let _ = iroh::tls::default_provider().as_ref().clone().install_default(); // fails only if already set
    Ok(reqwest::Client::builder()
        .user_agent("latchbell")
        .https_only(repo.starts_with("https:"))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

/// The latest released version, if it is newer than `current`.
async fn newer(repo: &str, current: &str) -> Result<Option<String>> {
    // GitHub redirects this to .../releases/tag/vX.Y.Z
    let r = client(repo)?.head(format!("{repo}/releases/latest")).send().await?.error_for_status()?;
    let tag = r.url().path().rsplit('/').next().unwrap_or_default().trim_start_matches('v').to_string();
    let latest = parse(&tag).context(t("could not read the latest version number", "nie rozpoznano numeru najnowszej wersji"))?;
    Ok((Some(latest) > parse(current)).then_some(tag))
}

async fn download(repo: &str, version: &str) -> Result<Vec<u8>> {
    let name = if cfg!(windows) { "latchbell.exe".into() } else { format!("latchbell-{}-{}", env::consts::OS, env::consts::ARCH) };
    let c = client(repo)?;
    let get = async |file: &str| -> Result<Vec<u8>> {
        let r = c.get(format!("{repo}/releases/download/v{version}/{file}")).send().await?.error_for_status()?;
        Ok(r.bytes().await?.to_vec())
    };
    let sums = String::from_utf8(get("SHA256SUMS").await?)?;
    let sum = sums.lines().find_map(|l| l.strip_suffix(&format!("  {name}"))).context(t("checksum missing", "brak sumy kontrolnej"))?;
    let data = get(&name).await?;
    let actual: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if actual != sum {
        bail!(t("wrong checksum, nothing was changed", "zła suma kontrolna, nic nie zmieniono"));
    }
    Ok(data)
}

/// For the menu: quick, and silent when offline.
pub async fn available() -> Option<String> {
    tokio::time::timeout(Duration::from_secs(2), newer(REPO, VERSION)).await.ok()?.ok()?
}

/// Updates this file and the installed copy. A running service notices the new file and restarts itself.
pub async fn update() -> Result<()> {
    let exe = env::current_exe()?;
    let newer = newer(REPO, VERSION).await.context(t("could not check for updates", "nie udało się sprawdzić aktualizacji"))?;
    let data = match &newer {
        Some(v) => {
            say!("Downloading version {v} (you have {VERSION})…", "Pobieram wersję {v} (masz {VERSION})…");
            download(REPO, v).await.context(t("could not download the update", "nie udało się pobrać aktualizacji"))?
        }
        None => fs::read(&exe)?,
    };
    let mut changed = false;
    for path in [exe, sys::installed_exe()] {
        if fs::read(&path).is_ok_and(|old| old != data) {
            sys::replace_exe(&path, &data)
                .with_context(|| tr!("cannot replace {} (administrator rights may be needed)", "nie mogę podmienić {} (może trzeba uprawnień administratora)", path.display()))?;
            say!("Updated {}", "Zaktualizowano {}", path.display());
            changed = true;
        }
    }
    match (newer, changed) {
        (Some(v), _) => say!("You now have version {v}. Start the program again; if the agent runs here, restart Claude Code too.", "Masz teraz wersję {v}. Uruchom program ponownie; jeśli to komputer z agentem, także Claude Code."),
        (None, true) => say!("The installed program is now version {VERSION}.", "Zainstalowany program ma teraz wersję {VERSION}."),
        (None, false) => say!("You have the latest version ({VERSION}).", "Masz najnowszą wersję ({VERSION})."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    /// A tiny stand-in for GitHub.
    async fn server(sum_of: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let sum: String = Sha256::digest(sum_of).iter().map(|b| format!("{b:02x}")).collect();
                let (status, body) = match req.split(' ').nth(1).unwrap() {
                    "/releases/latest" => ("302 Found\r\nLocation: /releases/tag/v1.10.0", String::new()),
                    "/releases/tag/v1.10.0" => ("200 OK", String::new()),
                    "/releases/download/v1.10.0/SHA256SUMS" => ("200 OK", ["latchbell.exe", "latchbell-linux-x86_64", "latchbell-linux-aarch64",
                        "latchbell-macos-x86_64", "latchbell-macos-aarch64"].map(|f| format!("{sum}  {f}\n")).concat()),
                    _ => ("200 OK", "program".into()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                s.write_all((head + &body).as_bytes()).await.unwrap();
            }
        });
        url
    }

    #[tokio::test]
    async fn only_newer_and_intact_releases() {
        let good = server("program").await;
        assert_eq!(newer(&good, "1.9.0").await.unwrap().as_deref(), Some("1.10.0"));
        assert_eq!(newer(&good, "1.10.0").await.unwrap(), None);
        assert_eq!(newer(&good, "2.0.0").await.unwrap(), None);
        assert_eq!(download(&good, "1.10.0").await.unwrap(), b"program");
        let err = download(&server("other").await, "1.10.0").await.unwrap_err();
        assert!(err.to_string().contains(t("checksum", "suma")), "{err}");
    }

    #[test]
    fn replaces_repeatedly() {
        let dir = env::temp_dir().join(format!("latchbell-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("latchbell.exe");
        for data in [b"1", b"2", b"3"] {
            sys::replace_exe(&exe, data).unwrap();
            assert_eq!(fs::read(&exe).unwrap(), data);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
