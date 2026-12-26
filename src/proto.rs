//! Wire format: one QUIC stream per request. JSON messages are length-prefixed.
use anyhow::{Context, Result, bail};
use iroh::{SecretKey, endpoint::RecvStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const ALPN: &[u8] = b"latchbell/1";
const MAX_JSON: u32 = 1 << 20;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Request {
    /// Must be the first request on a connection; answered once the host's owner decides.
    /// `proof` shows that the agent was given the code, not just the host's public id.
    Hello { name: String, proof: Option<[u8; 32]> },
    Exec { command: String, timeout: u64 },
    /// Followed by exactly `size` bytes.
    Put { path: String, size: u64 },
    /// The reply carries the size and is followed by that many bytes.
    Get { path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub hostname: String,
    pub os: String,
    pub shell: String,
    pub user: String,
    pub elevated: bool,
    /// None for permanent access.
    pub minutes_left: Option<u64>,
    /// Set when the owner granted permanent access: the id to use from now on.
    pub permanent_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Exit {
    pub code: Option<i32>,
    pub timed_out: bool,
}

pub type Reply<T> = std::result::Result<T, String>;

pub const FRAME_OUTPUT: u8 = 0;
pub const FRAME_EXIT: u8 = 1;

pub async fn write_json<W: AsyncWrite + Unpin>(w: &mut W, v: &impl Serialize) -> Result<()> {
    let b = serde_json::to_vec(v)?;
    if b.len() > MAX_JSON as usize {
        bail!("message too large");
    }
    w.write_u32(b.len() as u32).await?;
    w.write_all(&b).await?;
    Ok(())
}

pub async fn read_json<T: DeserializeOwned>(r: &mut RecvStream) -> Result<T> {
    let n = r.read_u32().await.context("connection closed")?;
    if n > MAX_JSON {
        bail!("message too large");
    }
    let mut b = vec![0; n as usize];
    r.read_exact(&mut b).await?;
    Ok(serde_json::from_slice(&b)?)
}

// --- connection code ---------------------------------------------------------

// Crockford base32: no I, L, O or U, so it survives being read over the phone.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 80 random bits as XXXX-XXXX-XXXX-XXXX. Both sides derive the host's one-off key from it,
/// so the code is all that is needed to find the host and be sure it is the right one.
pub fn new_code() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    let s: Vec<u8> = b.iter().map(|x| ALPHABET[(x & 31) as usize]).collect();
    Ok(s.chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-"))
}

/// Accepts any case, spacing and the usual misreadings. None if it is not a code.
fn normal(code: &str) -> Option<String> {
    let mut s = String::new();
    for c in code.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        s.push(c);
    }
    (s.len() == 16).then_some(s)
}

pub fn code_key(code: &str) -> Option<SecretKey> {
    Some(SecretKey::from_bytes(&blake3::derive_key("latchbell 2026-12 connection code", normal(code)?.as_bytes())))
}

pub fn code_proof(code: &str) -> Option<[u8; 32]> {
    Some(blake3::derive_key("latchbell 2026-12 code proof", normal(code)?.as_bytes()))
}

/// Name for a file being transferred, next to its destination.
pub fn part_name(path: &str) -> Result<String> {
    Ok(format!("{path}.latchbell-{}", new_code()?))
}

/// Makes remote-supplied text safe to print: it cannot move the cursor, hide itself or fake lines.
pub fn printable(s: &str) -> String {
    let bidi = |c| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    s.chars()
        .map(|c| match c {
            '\n' => "\n    ".to_string(),
            c if c.is_control() || bidi(c) => c.escape_unicode().to_string(),
            c => c.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let c = new_code().unwrap();
        assert_eq!(c.len(), 19);
        let k = code_key(&c).unwrap().public();
        assert_eq!(k, code_key(&format!(" {} ", c.to_lowercase().replace('-', " "))).unwrap().public());
        assert_eq!(code_key("0000-1111-0000-1111").unwrap().public(), code_key("oOoO-iIlL-0000-1111").unwrap().public());
        assert!(code_key("0000-1111-0000").is_none());
        assert!(code_key("web-server-ubuntu").is_none());
    }

    #[test]
    fn printable_neutralises_terminal_tricks() {
        assert_eq!(printable("a\x1b[2Kb\r\u{202e}"), "a\\u{1b}[2Kb\\u{d}\\u{202e}");
    }
}
