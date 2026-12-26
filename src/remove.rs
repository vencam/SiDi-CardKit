//! Mazání z karty: co na ní je a které soubory k čemu patří. Sám nic nemaže, to dělá `plan::remove`.
use crate::card::Card;
use crate::catalog::Catalog;
use crate::config::Config;
use crate::github::ext_of;
use crate::{import, missing, tr, Progress};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Arcade, Core, Game, Broken }

/// Jedna věc, kterou jde z karty smazat.
#[derive(Clone, Debug)]
pub struct Thing {
    pub kind: Kind,
    pub name: String,
    /// Systém hry, jinak prázdné.
    pub system: String,
    /// Složka na kartě.
    pub place: String,
    pub files: Vec<(String, u64)>,
    /// Klíč pro „Nechci“, když aplikace věc zná.
    pub key: Option<String>,
    /// ROM arkádové hry malými písmeny. Může ji používat víc her.
    rom: Option<String>,
    /// Jádro, které hra potřebuje.
    rbf: String,
    /// Text pro hledání malými písmeny. Na kartě bývá i přes sto tisíc her.
    find: String,
}

impl Thing {
    pub fn matches(&self, lower: &str) -> bool { self.find.contains(lower) }
}

#[derive(Clone, Default)]
pub struct Contents {
    pub things: Vec<Thing>,
    /// Kolik her má na kartě který systém: (název, je to počítač, počet).
    pub systems: Vec<(String, bool, usize)>,
    /// ROM arkádových her: klíč -> cesta a velikost.
    roms: HashMap<String, (String, u64)>,
}

/// Přesně to, co se smaže.
#[derive(Clone, Default, Debug)]
pub struct Plan {
    pub files: Vec<(String, u64)>,
    pub things: usize,
    pub notes: Vec<String>,
    pub keys: Vec<String>,
}

impl Plan {
    pub fn bytes(&self) -> u64 { self.files.iter().map(|f| f.1).sum() }
}

/// Uložené pozice, rekordy a nastavení se mezi hry nepočítají.
const SAVES: [&str; 6] = ["sav", "srm", "ram", "cfg", "ini", "nvr"];

fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}
fn stem(f: &str) -> &str {
    f.rsplit_once('.').map_or(f, |x| x.0)
}

/// BIOS nebo operační systém uložený mezi hrami: „[BIOS] Super CD-ROM System.pce“, „gba_bios.bin“, „kick31.rom“.
fn is_system(name: &str) -> bool {
    let n = name.to_lowercase();
    let mut words = n.split(|c: char| !c.is_alphanumeric());
    let rom = ["rom", "bin"].contains(&ext_of(&n).as_str());
    words.any(|w| w.ends_with("bios") || w.starts_with("syscard")) || n.contains("operating system")
        || rom && ["kick", "boot", "system"].iter().any(|s| stem(&n).strip_prefix(s).is_some_and(|r| r.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

/// Soubor jádra na kartě patří k názvu v ARC: „JTCPS1“ sedí na jtcps1.rbf i jtcps1_240101.rbf.
fn is_core(file: &str, rbf: &str) -> bool {
    !rbf.is_empty() && stem(file).to_lowercase().strip_prefix(&rbf.to_lowercase()).is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric()))
}

pub fn list(cfg: &Config, cat: &Catalog, card: &Card, fakes: &[PathBuf], p: &Progress) -> Result<Contents> {
    let root = &card.raw.root;
    let mut c = Contents::default();
    let titles: HashMap<String, &crate::catalog::Game> = cat.games.iter().map(|g| (g.mra.arc_file(&g.file).to_lowercase(), g)).collect();
    let arcs: Vec<&(String, u64)> = card.raw.files.iter().filter(|x| x.0.ends_with(".arc")).map(|x| x.1).collect();
    for (i, (rel, size)) in arcs.iter().enumerate() {
        p.check()?;
        if i % 20 == 0 { p.say(tr!("Čtu hry na kartě: {} z {}", "Reading games on the card: {} of {}", i + 1, arcs.len()), i as f32 / arcs.len() as f32); }
        let (dir, file) = split(rel);
        let text = std::fs::read(root.join(rel)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let get = |k: &str| text.lines().find_map(|l| l.trim().split_once('=').filter(|x| x.0.trim().eq_ignore_ascii_case(k)).map(|x| x.1.trim().trim_matches('"').to_string()));
        let rom = get("NAME").map(|n| format!("{dir}/{n}.rom").to_lowercase()).filter(|k| card.raw.files.contains_key(k));
        if let Some(k) = &rom { c.roms.insert(k.clone(), card.raw.files[k].clone()); }
        let g = titles.get(&file.to_lowercase());
        c.things.push(Thing {
            kind: Kind::Arcade, name: g.map_or(stem(file).to_string(), |g| g.mra.title(&g.file)), system: String::new(), place: dir.into(),
            files: vec![(rel.clone(), *size)], key: g.map(|g| missing::game_key(&g.file)), rom, rbf: get("RBF").unwrap_or_default(), find: String::new(),
        });
    }
    for x in &card.cores {
        let (dir, file) = split(&x.path);
        // Menu v kořeni karty je potřeba vždycky.
        if dir.is_empty() && ["core.rbf", "sidi128.rbf"].contains(&file.to_lowercase().as_str()) { continue }
        c.things.push(Thing {
            kind: Kind::Core, name: x.core.map_or(stem(file).to_string(), |i| cat.cores[i].title.clone()), system: String::new(), place: dir.into(),
            files: vec![(x.path.clone(), x.size)], key: x.core.map(|i| missing::core_key(&cat.cores[i])), rom: None, rbf: stem(file).into(), find: String::new(),
        });
    }
    let system: HashSet<String> = cfg.required.iter().flat_map(|r| r.alias.iter().chain([&r.file])).map(|n| n.to_lowercase()).collect();
    let mut seen = HashSet::new();
    for s in &cfg.game_systems {
        for d in std::iter::once(&s.dir).chain(&s.dirs) {
            if !seen.insert(d.to_lowercase()) { continue }
            p.say(tr!("Čtu na kartě složku {d}", "Reading the {d} folder on the card"), -1.0);
            let mut todo = vec![(d.clone(), 0)];
            while let Some((d, depth)) = todo.pop() {
                p.check()?;
                let Ok(rd) = std::fs::read_dir(root.join(&d)) else { continue };
                let mut here: Vec<(String, u64)> = Vec::new();
                for e in rd.flatten() {
                    let (Ok(t), n) = (e.file_type(), e.file_name().to_string_lossy().to_string()) else { continue };
                    if t.is_dir() && depth < 8 { todo.push((format!("{d}/{n}"), depth + 1)); }
                    else if t.is_file() && !system.contains(&n.to_lowercase()) && !is_system(&n) { here.push((n, e.metadata().map_or(0, |m| m.len()))); }
                }
                // Hra na CD je CUE i se všemi stopami.
                let mut part: HashSet<String> = HashSet::new();
                let mut discs: HashMap<String, Vec<(String, u64)>> = HashMap::new();
                for (n, _) in here.iter().filter(|x| ext_of(&x.0) == "cue") {
                    let names = import::tracks(&root.join(&d).join(n)).unwrap_or_default();
                    let v: Vec<_> = here.iter().filter(|x| names.iter().any(|t| t.eq_ignore_ascii_case(&x.0))).cloned().collect();
                    part.extend(v.iter().map(|x| x.0.clone()));
                    discs.insert(n.clone(), v);
                }
                for (n, size) in here.iter().filter(|x| !part.contains(&x.0)) {
                    let e = ext_of(n);
                    if SAVES.contains(&e.as_str()) || !(s.ext.contains(&e) || s.maybe.contains(&e) || e == "cue") { continue }
                    let files = std::iter::once(&(n.clone(), *size)).chain(discs.get(n).into_iter().flatten()).map(|x| (format!("{d}/{}", x.0), x.1)).collect();
                    c.things.push(Thing { kind: Kind::Game, name: stem(n).into(), system: s.name.clone(), place: d.clone(), files, key: None, rom: None, rbf: String::new(), find: String::new() });
                }
            }
        }
    }
    for s in &cfg.game_systems {
        let n = c.things.iter().filter(|t| t.kind == Kind::Game && t.system == s.name).count();
        if n > 0 { c.systems.push((s.name.clone(), s.computer.unwrap_or(false), n)); }
    }
    c.systems.sort_by_key(|x| std::cmp::Reverse(x.2));
    for f in fakes {
        let Ok(rel) = f.strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let (dir, file) = split(&rel);
        c.things.push(Thing { kind: Kind::Broken, name: file.into(), system: String::new(), place: dir.into(), files: vec![(rel.clone(), f.metadata().map_or(0, |m| m.len()))], key: None, rom: None, rbf: String::new(), find: String::new() });
    }
    for t in &mut c.things { t.find = format!("{}\n{}\n{}", t.name, t.system, t.files[0].0).to_lowercase(); }
    c.things.sort_by_cached_key(|t| (t.kind as u8, t.name.to_lowercase(), t.place.to_lowercase()));
    Ok(c)
}

impl Contents {
    /// Velikost i se složenou ROM.
    pub fn size(&self, t: &Thing) -> u64 {
        t.files.iter().map(|f| f.1).sum::<u64>() + t.rom.as_ref().and_then(|r| self.roms.get(r)).map_or(0, |r| r.1)
    }

    pub fn plan(&self, picked: &BTreeSet<usize>) -> Plan {
        let mut pl = Plan { things: picked.len(), ..Default::default() };
        let mine = |i: &usize| picked.contains(i);
        let mut users: HashMap<&String, Vec<usize>> = HashMap::new();
        for (i, t) in self.things.iter().enumerate() {
            if let Some(r) = &t.rom { users.entry(r).or_default().push(i); }
        }
        let (mut roms, mut shared) = (BTreeSet::new(), 0);
        for t in picked.iter().filter_map(|i| self.things.get(*i)) {
            pl.files.extend(t.files.iter().cloned());
            pl.keys.extend(t.key.clone());
            // ROM se smaže, až když ji nepoužívá žádná hra, která na kartě zůstane.
            if let Some(r) = &t.rom { if users[r].iter().all(mine) { roms.insert(r.clone()); } else { shared += 1; } }
            if t.kind == Kind::Core {
                let n = self.things.iter().enumerate().filter(|(i, x)| x.kind == Kind::Arcade && !mine(i) && x.place.eq_ignore_ascii_case(&t.place) && is_core(split(&t.files[0].0).1, &x.rbf)).count();
                if n > 0 { pl.notes.push(tr!("Bez jádra {} nepůjdou spustit hry, které na kartě zůstanou: {n}.", "Without the {} core, games that stay on the card will not start: {n}.", t.name)); }
            }
        }
        if shared > 0 { pl.notes.push(tr!("Soubory ROM, které zůstanou, protože je používá i jiná hra: {shared}.", "ROM files that stay because another game uses them too: {shared}.")); }
        // Nejdřív záznamy her, až potom jejich ROM: po přerušení nezůstane hra bez ROM.
        pl.files.extend(roms.iter().filter_map(|r| self.roms.get(r)).cloned());
        let mut seen = HashSet::new();
        pl.files.retain(|f| seen.insert(f.0.to_lowercase()));
        pl
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn tree(d: &Path) -> Vec<String> {
        let (mut v, mut todo) = (Vec::new(), vec![d.to_path_buf()]);
        while let Some(x) = todo.pop() {
            for e in std::fs::read_dir(x).unwrap().flatten() {
                if e.path().is_dir() { todo.push(e.path()) }
                v.push(e.path().strip_prefix(d).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
        v.sort();
        v
    }

    #[test]
    fn system_files() {
        for n in ["[BIOS] Super CD-ROM System (Japan) (v3.0).pce", "gba_bios.bin", "fdsbios.bin", "syscard3.pce", "kick31.rom", "boot.rom", "boot0.rom", "ADAM Elementary Operating System Revision 5.rom"] { assert!(is_system(n), "{n}"); }
        for n in ["Bioship Paladin (USA).md", "Biosphere.adf", "3 Ninjas Kick Back (U).smc", "Alfa Boot.atr", "19BOOT.D64", "Kickle Cubicle.nes", "Boot Camp.bin"] { assert!(!is_system(n), "{n}"); }
    }

    #[test]
    fn removes_only_what_belongs() {
        let top = std::env::temp_dir().join(format!("cardkit-mazani-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (root, data) = (top.join("karta"), top.join("data"));
        let put = |f: &str, d: &str| { let t = root.join(f); std::fs::create_dir_all(t.parent().unwrap()).unwrap(); std::fs::write(t, d).unwrap(); };
        for (f, d) in [
            ("sidi128.rbf", "menu"), ("firmware.upg", "fw"), ("Arcade/jtcps1.rbf", "jadro"), ("Arcade/jtcps15.rbf", "jine jadro"),
            ("Arcade/Prvni.arc", "[ARC]\nRBF=JTCPS1\nNAME=SPOLECNA\n"), ("Arcade/Druha.arc", "[ARC]\nRBF=JTCPS1\nNAME=SPOLECNA\n"), ("Arcade/spolecna.rom", "rom"),
            ("Arcade/Treti.arc", "[ARC]\nRBF=JTCPS15\nNAME=TRETI\n"), ("Arcade/treti.rom", "rom3"), ("Arcade/treti.ram", "rekordy"), ("Arcade/ROMS/pow.zip", "<html>"),
            ("NES/Hra.nes", "nes"), ("NES/Hra.sav", "pozice"), ("GBA/gba_bios.bin", "bios"), ("TGFX16/[BIOS] Karta (v3.0).pce", "bios"),
            ("TGFX16/Disk/Disk.cue", "FILE \"Disk 1.bin\" BINARY\nFILE \"Disk 2.bin\" BINARY\n"), ("TGFX16/Disk/Disk 1.bin", "1"), ("TGFX16/Disk/Disk 2.bin", "2"),
        ] { put(f, d); }
        let p = Progress::silent();
        let cfg = Config::load(&data).unwrap();
        let cat = Catalog { board: crate::config::Board::SiDi128, cores: vec![], menu: None, firmware: None, games: vec![], known: HashMap::new(), known_firmware: HashMap::new(), notes: vec![], info: vec![], complete: true };
        let card = crate::card::compare(crate::card::read(&root, None, &p).unwrap(), &cat);
        let c = list(&cfg, &cat, &card, &[root.join("Arcade/ROMS/pow.zip"), top.join("jinde.zip")], &p).unwrap();
        let names: Vec<_> = c.things.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Druha", "Prvni", "Treti", "jtcps1", "jtcps15", "Disk", "Hra", "pow.zip"]);
        assert_eq!(c.systems.iter().map(|s| (s.1, s.2)).collect::<Vec<_>>(), [(false, 1), (false, 1)]);
        let plan = |n: &[&str]| c.plan(&c.things.iter().enumerate().filter(|x| n.contains(&x.1.name.as_str())).map(|x| x.0).collect());
        let files = |pl: &Plan| pl.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
        // Společná ROM zůstane, dokud ji potřebuje druhá hra.
        assert_eq!(files(&plan(&["Prvni"])), ["Arcade/Prvni.arc"]);
        assert_eq!(files(&plan(&["Prvni", "Druha"])), ["Arcade/Druha.arc", "Arcade/Prvni.arc", "Arcade/spolecna.rom"]);
        let core = plan(&["jtcps1"]);
        assert!(core.notes.len() == 1 && core.notes[0].ends_with(": 2."), "{:?}", core.notes);
        assert!(plan(&["jtcps1", "Prvni", "Druha"]).notes.is_empty());

        let before = tree(&root);
        let pl = plan(&["Treti", "Disk", "Hra", "pow.zip"]);
        let r = crate::plan::remove(&data, &root, &pl.files, &p).unwrap();
        assert_eq!((r.files, r.errors.len(), r.cancelled), (7, 0, false));
        let gone = ["Arcade/ROMS/pow.zip", "Arcade/Treti.arc", "Arcade/treti.rom", "NES/Hra.nes", "TGFX16/Disk", "TGFX16/Disk/Disk 1.bin", "TGFX16/Disk/Disk 2.bin", "TGFX16/Disk/Disk.cue"];
        assert_eq!(tree(&root), before.iter().filter(|f| !gone.contains(&f.as_str())).cloned().collect::<Vec<_>>());
        // Ze zálohy jde všechno vrátit.
        let b = r.backup.unwrap();
        for (f, n) in &pl.files { assert_eq!(std::fs::metadata(b.join(f)).unwrap().len(), *n); }
        assert_eq!(std::fs::read(b.join("Arcade/treti.rom")).unwrap(), b"rom3");
        assert!(crate::plan::remove(&data, &root, &[("../data/x".into(), 1)], &p).unwrap().errors.len() == 1);
        // Zrušené mazání nesmaže nic.
        let now = tree(&root);
        p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(crate::plan::remove(&data, &root, &files(&plan(&["Prvni"])).into_iter().map(|f| (f, 1)).collect::<Vec<_>>(), &p).unwrap().cancelled);
        assert_eq!(tree(&root), now);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
