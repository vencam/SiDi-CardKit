//! Upravitelná konfigurace zdrojů. Výchozí podoba je v `sources.json`, uživatelská kopie leží ve složce s daty.
use crate::tr;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const DEFAULT: &str = include_str!("sources.json");

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Deserialize)]
pub enum Board {
    SiDi,
    SiDi128,
}

impl Board {
    pub fn name(self) -> &'static str {
        match self {
            Board::SiDi => "SiDi",
            Board::SiDi128 => "SiDi128",
        }
    }
}

#[derive(Clone, Deserialize)]
pub struct Published {
    pub repo: String,
    pub path: String,
}

#[derive(Clone, Deserialize)]
pub struct Source {
    pub id: String,
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
}
#[derive(Clone, Deserialize)]
pub struct SystemRule {
    pub source: String,
    pub path: String,
    pub dest: String,
    pub group: String,
}
#[derive(Clone, Deserialize)]
pub struct MenuRule {
    pub board: Board,
    pub source: String,
    pub path: String,
    pub file: String,
}
#[derive(Clone, Deserialize)]
pub struct FirmwareRule {
    pub board: Board,
    pub source: String,
    pub path: String,
    #[serde(default)]
    pub step: Option<u32>,
}
#[derive(Clone, Deserialize)]
pub struct ArcadeRule {
    pub board: Board,
    pub source: String,
    pub rbf: String,
    pub mra: String,
    #[serde(default)]
    pub mra_alt: String,
    #[serde(default)]
    pub archives: bool,
    pub dest: String,
    pub group: String,
}
#[derive(Clone, Deserialize)]
pub struct Requirement {
    pub folder: String,
    pub file: String,
    pub what: Text,
    pub get: Text,
    /// Kde ho projekt sám zveřejňuje: repozitář a cesta k souboru nebo zipu. Pak ho aplikace umí stáhnout.
    #[serde(default)]
    pub source: Option<Published>,
    /// Přesná velikost, když je daná.
    #[serde(default)]
    pub size: Option<u64>,
    /// Jiné obvyklé názvy téhož souboru, na kartu se uloží pod správným.
    #[serde(default)]
    pub alias: Vec<String>,
    /// Dá se získat zdarma a legálně.
    #[serde(default)]
    pub free: bool,
}
/// Text z konfigurace v obou jazycích.
#[derive(Clone, Deserialize)]
pub struct Text {
    pub cs: String,
    pub en: String,
}
impl Text {
    pub fn get(&self) -> &str {
        if crate::is_czech() { &self.cs } else { &self.en }
    }
}
/// Soubor hry podle MAME: kontrolní součet, zipy, ve kterých bývá, a součty kusů, na které ho novější MAME rozdělilo.
#[derive(Clone, Deserialize)]
pub struct RomPart {
    pub crc: String,
    pub zips: Vec<String>,
    #[serde(default)]
    pub join: Vec<String>,
}
#[derive(Clone, Deserialize)]
pub struct FreeGames {
    pub url: String,
    pub sets: Vec<String>,
}
/// Kam patří hry jednoho počítače nebo konzole a podle čeho se poznají.
#[derive(Clone, Deserialize)]
pub struct GameSystem {
    /// Počítač, jinak konzole. Starší uživatelská konfigurace to neuvádí, doplní se z vestavěné.
    #[serde(default)]
    pub computer: Option<bool>,
    pub name: String,
    /// Složka, kterou jádro na kartě otevírá.
    pub dir: String,
    /// Jiné obvyklé názvy té složky.
    #[serde(default)]
    pub dirs: Vec<String>,
    /// Přípony, které jiný systém nepoužívá.
    #[serde(default)]
    pub ext: Vec<String>,
    /// Přípony společné víc systémům, rozhodne složka nebo uživatel.
    #[serde(default)]
    pub maybe: Vec<String>,
    /// Podle čeho se pozná složka v počítači.
    #[serde(default)]
    pub words: Vec<String>,
}
#[derive(Clone, Deserialize)]
pub struct Config {
    pub sources: Vec<Source>,
    pub systems: Vec<SystemRule>,
    pub menu: Vec<MenuRule>,
    pub firmware: Vec<FirmwareRule>,
    pub arcade: Vec<ArcadeRule>,
    pub alt_dir: String,
    pub skip_dirs: Vec<String>,
    pub support_ext: Vec<String>,
    pub only_if_missing: Vec<String>,
    pub support_dest: HashMap<String, String>,
    pub names: HashMap<String, String>,
    pub required: Vec<Requirement>,
    pub free_games: FreeGames,
    /// Doplňky k popisům her, které soubor určují jen názvem.
    #[serde(default)]
    pub rom_parts: HashMap<String, RomPart>,
    #[serde(default)]
    pub game_systems: Vec<GameSystem>,
}

/// Složka s mezipamětí, zálohami a konfigurací.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SIDI_CARDKIT_DATA") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("SiDi CardKit")
}

pub fn config_path(data: &Path) -> PathBuf {
    data.join("sources.json")
}

impl Config {
    pub fn default_config() -> Config {
        serde_json::from_str(DEFAULT).expect("výchozí konfigurace je platná")
    }

    /// Načte uživatelskou konfiguraci; když není, platí vestavěná, takže novější verze aplikace může přinést lepší.
    pub fn load(data: &Path) -> Result<Config> {
        let p = config_path(data);
        if !p.exists() {
            return Ok(Self::default_config());
        }
        let text = std::fs::read_to_string(&p).with_context(|| tr!("Nejde přečíst {}", "Cannot read {}", p.display()))?;
        let mut c: Config = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .with_context(|| tr!("Chyba v konfiguraci {}", "Error in configuration {}", p.display()))?;
        let own = Self::default_config().game_systems;
        if c.game_systems.is_empty() { c.game_systems = own.clone(); }
        for s in c.game_systems.iter_mut().filter(|s| s.computer.is_none()) {
            s.computer = own.iter().find(|o| o.dir.eq_ignore_ascii_case(&s.dir)).and_then(|o| o.computer);
        }
        Ok(c)
    }

    pub fn source(&self, id: &str) -> Result<&Source> {
        self.sources.iter().find(|s| s.id == id).with_context(|| tr!("V konfiguraci chybí zdroj „{id}“", "The configuration has no source “{id}”"))
    }

    pub fn skips_dir(&self, dir: &str) -> bool {
        self.skip_dirs.iter().any(|d| d.eq_ignore_ascii_case(dir))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_is_valid() {
        let c = super::Config::default_config();
        assert!(c.source("sidi").is_ok());
        for r in &c.arcade {
            assert!(c.source(&r.source).is_ok());
        }
        let mut own = std::collections::HashSet::new();
        for s in &c.game_systems {
            assert!(!s.ext.is_empty() || !s.maybe.is_empty(), "{}", s.name);
            for e in &s.ext { assert!(own.insert(e.clone()), "příponu {e} mají dva systémy"); }
        }
    }
}
