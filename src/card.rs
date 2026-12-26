//! Analýza karty. Jen čte, nic na ní nemění.
use crate::catalog::{stem_of, Catalog};
use crate::config::Board;
use crate::github::{ext_of, git_sha_file};
use crate::{tr, win, Progress};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Current,
    /// Známá starší verze, datum vydání je-li v názvu.
    Older(Option<u32>),
    /// Jádro se poznalo podle názvu, ale obsah neodpovídá žádné verzi v repozitáři.
    Differs,
    /// Jádro pro jinou desku.
    OtherBoard,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct CardCore {
    /// Cesta od kořene karty s lomítky.
    pub path: String,
    pub size: u64,
    pub sha: String,
    pub core: Option<usize>,
    pub status: Status,
}

#[derive(Clone, Debug, Default)]
pub struct Raw {
    pub root: PathBuf,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    /// Všechny soubory ve složkách s jádry a v kořeni: malá písmena -> skutečná cesta a velikost.
    pub files: HashMap<String, (String, u64)>,
    pub shas: HashMap<String, String>,
    /// Čas poslední změny, podle něj se při rychlé kontrole pozná nezměněný soubor.
    pub times: HashMap<String, std::time::SystemTime>,
    pub board: Option<Board>,
    pub empty: bool,
    /// Složky s jádry bez atributu „systémový“, které menu SiDi neukáže.
    pub hidden_dirs: Vec<String>,
}

#[derive(Clone)]
pub struct Card {
    pub raw: Raw,
    pub cores: Vec<CardCore>,
    pub menu_ok: Option<bool>,
    pub firmware: Option<Option<u32>>,
}

const CORE_DIRS: [&str; 3] = ["computer", "console", "arcade"];

/// Projde kořen a složky s jádry. Složky s hrami vynechává, bývají v nich desítky tisíc souborů.
/// `old` je předchozí načtení: co má stejnou velikost i čas, se znovu nečte.
pub fn read(root: &Path, old: Option<&Raw>, p: &Progress) -> Result<Raw> {
    let mut r = Raw { root: root.to_path_buf(), fs: win::file_system(root), ..Default::default() };
    (r.total, r.free) = win::free_space(root);
    p.say(tr!("Čtu obsah karty", "Reading the card"), -1.0);
    let mut dirs = Vec::new();
    let mut entries = 0;
    for e in std::fs::read_dir(root).with_context(|| tr!("Nejde otevřít {}", "Cannot open {}", root.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        let t = e.file_type()?;
        if name.eq_ignore_ascii_case("System Volume Information") || name.starts_with('$') {
            continue;
        }
        entries += 1;
        if t.is_dir() {
            let known = CORE_DIRS.contains(&name.to_lowercase().as_str());
            let system = win::is_system(&e.path());
            // Karty připravené jinak mívají jádra i ve vlastních složkách bez atributu.
            let cores = known || system || holds_cores(&e.path());
            if cores && !system {
                r.hidden_dirs.push(name.clone());
            }
            if cores {
                dirs.push(name);
            }
        } else if t.is_file() {
            let m = e.metadata()?;
            r.times.extend(m.modified().ok().map(|t| (name.to_lowercase(), t)));
            r.files.insert(name.to_lowercase(), (name, m.len()));
        }
    }
    r.empty = entries == 0;
    while let Some(d) = dirs.pop() {
        p.check()?;
        p.say(tr!("Čtu složku {d}", "Reading folder {d}"), -1.0);
        for e in std::fs::read_dir(root.join(&d))? {
            let e = e?;
            let rel = format!("{d}/{}", e.file_name().to_string_lossy());
            let t = e.file_type()?;
            if t.is_dir() && rel.matches('/').count() < 5 {
                dirs.push(rel);
            } else if t.is_file() {
                let m = e.metadata()?;
                r.times.extend(m.modified().ok().map(|t| (rel.to_lowercase(), t)));
                r.files.insert(rel.to_lowercase(), (rel, m.len()));
            }
        }
    }
    r.board = match (r.files.contains_key("sidi128.rbf"), r.files.contains_key("core.rbf")) {
        (true, _) => Some(Board::SiDi128),
        (false, true) => Some(Board::SiDi),
        _ => None,
    };
    // Otisky jader, firmwaru a doprovodných ROM. ROM složených arkádových her se nečtou.
    let todo: Vec<(String, String, u64)> = r.files.iter().filter(|(k, v)| {
        let e = ext_of(k);
        let in_root = !k.contains('/');
        e == "rbf" || (in_root && v.1 <= 4 << 20 && matches!(e.as_str(), "rom" | "ram" | "r01" | "upg"))
            || (!in_root && !k.starts_with("arcade/") && v.1 <= 4 << 20 && matches!(e.as_str(), "rom" | "ram" | "r01"))
    }).map(|(k, v)| (k.clone(), v.0.clone(), v.1)).collect();
    let all: u64 = todo.iter().map(|t| t.2).sum::<u64>().max(1);
    let mut done = 0;
    for (i, (key, rel, size)) in todo.iter().enumerate() {
        p.check()?;
        p.say(tr!("Porovnávám verze: {} z {}", "Comparing versions: {} of {}", i + 1, todo.len()), done as f32 / all as f32);
        let known = old.filter(|o| r.times.get(key).is_some_and(|t| o.times.get(key) == Some(t)) && o.files.get(key).is_some_and(|f| f.1 == *size)).and_then(|o| o.shas.get(key));
        if let Some(s) = known {
            r.shas.insert(key.clone(), s.clone());
            done += size;
            continue;
        }
        let sha = git_sha_file(&root.join(rel)).with_context(|| tr!("Nejde přečíst {rel}", "Cannot read {rel}"))?;
        r.shas.insert(key.clone(), sha);
        done += size;
    }
    Ok(r)
}

/// Nahlédne jen na začátek složky, protože složky s hrami bývají obrovské.
fn holds_cores(d: &Path) -> bool {
    std::fs::read_dir(d).is_ok_and(|it| it.flatten().take(2000).any(|e| ext_of(&e.file_name().to_string_lossy()) == "rbf"))
}

/// Porovná přečtenou kartu s katalogem.
pub fn compare(raw: Raw, cat: &Catalog) -> Card {
    let menu_name = cat.menu.as_ref().map(|m| m.0.to_lowercase()).unwrap_or_default();
    let mut cores = Vec::new();
    for (key, (rel, size)) in &raw.files {
        if ext_of(key) != "rbf" || *key == menu_name {
            continue;
        }
        let sha = raw.shas.get(key).cloned().unwrap_or_default();
        let (core, status) = match cat.known.get(&sha) {
            Some(k) if k.other_board => (None, Status::OtherBoard),
            Some(k) => match k.core {
                Some(i) if cat.cores[i].rbf.sha() == sha => (Some(i), Status::Current),
                Some(i) => (Some(i), Status::Older(k.date)),
                None => (None, Status::Unknown),
            },
            None => match by_name(cat, key) {
                Some(i) => (Some(i), Status::Differs),
                None => (None, Status::Unknown),
            },
        };
        cores.push(CardCore { path: rel.clone(), size: *size, sha, core, status });
    }
    cores.sort_by_key(|c| c.path.to_lowercase());
    let menu_ok = cat.menu.as_ref().and_then(|(f, b)| raw.shas.get(&f.to_lowercase()).map(|s| *s == b.sha));
    let firmware = raw.shas.get("firmware.upg").map(|s| cat.known_firmware.get(s).copied());
    Card { raw, cores, menu_ok, firmware }
}

fn by_name(cat: &Catalog, key: &str) -> Option<usize> {
    let file = key.rsplit('/').next().unwrap();
    let stem = stem_of(file);
    let arcade = key.contains("arcade") || key.contains("jotego");
    let hits: Vec<usize> = cat.cores.iter().enumerate()
        .filter(|(_, c)| c.stem == stem || c.file.eq_ignore_ascii_case(file)).map(|x| x.0).collect();
    let same: Vec<usize> = hits.iter().copied().filter(|i| cat.cores[*i].arcade == arcade).collect();
    match (&same[..], &hits[..]) {
        ([i], _) | ([], [i]) => Some(*i),
        _ => None,
    }
}
