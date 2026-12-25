//! Replaces this program with the newest GitHub release.
use crate::sys;
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{env, fs, time::Duration};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
// Fixed on purpose: an administrator's process may inherit variables that an ordinary user has set.
const REPO: &str = "https://github.com/dariuszim/remogent";

pub fn parse(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = v.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn client(repo: &str) -> Result<reqwest::Client> {
    let _ = iroh::tls::default_provider().as_ref().clone().install_default(); // fails only if already set
    Ok(reqwest::Client::builder()
        .user_agent("remogent")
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
    let latest = parse(&tag).context("nie rozpoznano numeru najnowszej wersji")?;
    Ok((Some(latest) > parse(current)).then_some(tag))
}

async fn download(repo: &str, version: &str) -> Result<Vec<u8>> {
    let name = if cfg!(windows) { "remogent.exe".into() } else { format!("remogent-{}-{}", env::consts::OS, env::consts::ARCH) };
    let c = client(repo)?;
    let get = async |file: &str| -> Result<Vec<u8>> {
        let r = c.get(format!("{repo}/releases/download/v{version}/{file}")).send().await?.error_for_status()?;
        Ok(r.bytes().await?.to_vec())
    };
    let sums = String::from_utf8(get("SHA256SUMS").await?)?;
    let sum = sums.lines().find_map(|l| l.strip_suffix(&format!("  {name}"))).context("brak sumy kontrolnej")?;
    let data = get(&name).await?;
    let actual: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if actual != sum {
        bail!("zła suma kontrolna, nic nie zmieniono");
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
    let newer = newer(REPO, VERSION).await.context("nie udało się sprawdzić aktualizacji")?;
    let data = match &newer {
        Some(v) => {
            println!("Pobieram wersję {v} (masz {VERSION})…");
            download(REPO, v).await.context("nie udało się pobrać aktualizacji")?
        }
        None => fs::read(&exe)?,
    };
    let mut changed = false;
    for path in [exe, sys::installed_exe()] {
        if fs::read(&path).is_ok_and(|old| old != data) {
            sys::replace_exe(&path, &data)
                .with_context(|| format!("nie mogę podmienić {} (może trzeba uprawnień administratora)", path.display()))?;
            println!("Zaktualizowano {}", path.display());
            changed = true;
        }
    }
    match (newer, changed) {
        (Some(v), _) => println!("Masz teraz wersję {v}. Uruchom program ponownie; jeśli to komputer z agentem, także Claude Code."),
        (None, true) => println!("Zainstalowany program ma teraz wersję {VERSION}."),
        (None, false) => println!("Masz najnowszą wersję ({VERSION})."),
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
                    "/releases/download/v1.10.0/SHA256SUMS" => ("200 OK", ["remogent.exe", "remogent-linux-x86_64", "remogent-linux-aarch64",
                        "remogent-macos-x86_64", "remogent-macos-aarch64"].map(|f| format!("{sum}  {f}\n")).concat()),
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
        let err = download(&server("inny").await, "1.10.0").await.unwrap_err();
        assert!(err.to_string().contains("suma"), "{err}");
    }

    #[test]
    fn replaces_repeatedly() {
        let dir = env::temp_dir().join(format!("remogent-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("remogent.exe");
        for data in [b"1", b"2", b"3"] {
            sys::replace_exe(&exe, data).unwrap();
            assert_eq!(fs::read(&exe).unwrap(), data);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
