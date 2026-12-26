//! English, or Polish where the system speaks it. Another language: turn the pair into a list.
use std::sync::OnceLock;

pub fn polish() -> bool {
    static POLISH: OnceLock<bool> = OnceLock::new();
    *POLISH.get_or_init(|| {
        let set = |n: &&str| std::env::var(n).ok().filter(|v| !v.is_empty());
        if let Some(v) = set(&"LATCHBELL_LANG") {
            return v.starts_with("pl");
        }
        #[cfg(windows)]
        return unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff == 0x15;
        #[cfg(unix)]
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|n| set(n)).is_some_and(|v| v.starts_with("pl"))
    })
}

pub fn t(en: &'static str, pl: &'static str) -> &'static str {
    if polish() { pl } else { en }
}

/// `format!` in the right language.
macro_rules! tr {
    ($en:literal, $pl:literal $(, $a:expr)* $(,)?) => {
        if $crate::lang::polish() { format!($pl $(, $a)*) } else { format!($en $(, $a)*) }
    };
}

/// `println!` in the right language.
macro_rules! say {
    ($($a:tt)*) => { println!("{}", tr!($($a)*)) };
}
