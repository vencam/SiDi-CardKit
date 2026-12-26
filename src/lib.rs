//! Logika aplikace SiDi CardKit: katalog z GitHubu, analýza karty, skládání arkádových her a zápis.
pub mod archive;
pub mod card;
pub mod catalog;
pub mod config;
pub mod games;
pub mod github;
pub mod import;
pub mod missing;
pub mod mra;
pub mod plan;
pub mod remove;
pub mod seen;
pub mod supply;
pub mod win;

use std::sync::atomic::{AtomicBool, Ordering};

static CZECH: AtomicBool = AtomicBool::new(false);

pub fn is_czech() -> bool {
    CZECH.load(Ordering::Relaxed)
}
pub fn set_czech(on: bool) {
    CZECH.store(on, Ordering::Relaxed);
}

/// Zpráva, která se uchovává, a proto musí jít přepnout do druhého jazyka i později.
#[derive(Clone, Debug, PartialEq)]
pub struct Both {
    pub cs: String,
    pub en: String,
}
impl std::fmt::Display for Both {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(if is_czech() { &self.cs } else { &self.en })
    }
}
impl From<String> for Both {
    fn from(s: String) -> Both { Both { cs: s.clone(), en: s } }
}
pub fn join(v: &[Both]) -> String {
    v.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(" ")
}

/// Jako `tr!`, ale v obou jazycích najednou.
#[macro_export]
macro_rules! both {
    ($cs:literal, $en:literal $(, $($a:tt)*)?) => {
        $crate::Both { cs: format!($cs $(, $($a)*)?), en: format!($en $(, $($a)*)?) }
    };
}

/// Text ve zvoleném jazyce: nejdřív česky, potom anglicky.
#[macro_export]
macro_rules! tr {
    ($cs:literal, $en:literal $(, $($a:tt)*)?) => {
        if $crate::is_czech() { format!($cs $(, $($a)*)?) } else { format!($en $(, $($a)*)?) }
    };
}
use std::sync::Arc;

/// Průběh dlouhé operace, který si rozhraní může kdykoli přečíst nebo ji zrušit.
#[derive(Clone)]
pub struct Progress {
    pub cancel: Arc<AtomicBool>,
    sink: Arc<dyn Fn(String, f32) + Send + Sync>,
}

impl Progress {
    pub fn new(f: impl Fn(String, f32) + Send + Sync + 'static) -> Self {
        Progress { cancel: Arc::new(AtomicBool::new(false)), sink: Arc::new(f) }
    }
    pub fn silent() -> Self {
        Self::new(|_, _| {})
    }
    /// `part` je 0..1, záporná hodnota znamená neznámý rozsah.
    pub fn say(&self, text: impl Into<String>, part: f32) {
        (self.sink)(text.into(), part);
    }
    pub fn check(&self) -> anyhow::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            anyhow::bail!("{}", tr!("Operace byla zrušena.", "The operation was cancelled."));
        }
        Ok(())
    }
}

pub fn human_size(b: u64) -> String {
    let b = b as f64;
    let s = if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} kB", b / 1e3)
    } else {
        format!("{b} B")
    };
    if is_czech() { s.replace('.', ",") } else { s }
}

/// Datum z názvu souboru (YYMMDD) ve zvyklostech zvoleného jazyka.
pub fn human_date(d: u32) -> String {
    if is_czech() {
        format!("{}. {}. 20{:02}", d % 100, d / 100 % 100, d / 10000)
    } else {
        format!("20{:02}-{:02}-{:02}", d / 10000, d / 100 % 100, d % 100)
    }
}
