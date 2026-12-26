//! Hry: co z popisů arkád jde složit ze souborů uživatele, co chybí a kam patří ostatní hry.
use crate::card::Card;
use crate::catalog::{Catalog, Game};
use crate::config::Config;
use crate::github::ext_of;
use crate::mra::{close_packs, list_zip, missing_parts, nested_zips, parts, rom_size, Place, Rom, RomSet, ZipEntry};
use crate::{archive, tr, Progress};
use anyhow::Result;
use std::collections::{BTreeSet, BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Zipy se soubory ROM, které má uživatel k dispozici.
#[derive(Default, Clone)]
pub struct Library {
    zips: HashMap<String, Vec<Place>>,
    /// Archivy, které se nepovedlo přečíst, i s důvodem.
    pub problems: Vec<String>,
    /// Soubory s příponou zip, které zipy nejsou, třeba uložená chybová stránka místo hry.
    pub fakes: Vec<String>,
    /// Kde ty soubory leží.
    pub fake_files: Vec<PathBuf>,
    /// Všechny archivy 7z a rar ve složkách.
    packs: Vec<PathBuf>,
    /// Zipy nalezené podle obsahu, pod názvem, který hra čeká.
    alias: HashMap<String, Vec<Place>>,
    known: Vec<Alias>,
}

/// Archiv, ve kterém se našla hra podle obsahu. Pamatuje se, dokud se archiv nezmění nebo nezmizí.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Alias {
    zip: String,
    /// Zip, ze kterého se čte. U 7z a rar je v mezipaměti.
    path: PathBuf,
    inner: Option<usize>,
    /// Archiv uživatele, jeho velikost a čas změny.
    from: PathBuf,
    stamp: (u64, u64),
}

/// Výsledek hledání podle obsahu.
#[derive(Default)]
pub struct Looked {
    pub archives: usize,
    pub games: usize,
    pub failed: Vec<String>,
}

fn stamp(f: &Path) -> Option<(u64, u64)> {
    let m = f.metadata().ok()?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()))
}

impl Library {
    /// Názvy zipů, které potřebuje aspoň jedna hra.
    pub fn wanted(cat: &Catalog) -> HashSet<String> {
        cat.games.iter().flat_map(|g| &g.mra.roms).flat_map(|r| &r.zips).map(|z| z.to_lowercase()).collect()
    }

    /// `store` je složka v mezipaměti pro hry vybrané z archivů 7z a rar.
    pub fn scan(folders: &[PathBuf], card: Option<&Card>, store: &Path, wanted: &HashSet<String>, p: &Progress) -> Result<Library> {
        let mut l = Library::default();
        let mut packs = Vec::new();
        for f in folders {
            // Jen vybraná složka: jméno poslední podsložky by na obrazovce zůstalo i u další práce.
            p.say(tr!("Hledám zipy s hrami v {}", "Looking for game zips in {}", f.display()), -1.0);
            l.walk(f, 0, &mut packs, p)?;
        }
        l.archives(&packs, store, wanted, p)?;
        p.say(tr!("Kontroluju zipy s hrami", "Checking the game zips"), -1.0);
        if let Some(c) = card {
            for (key, (rel, _)) in &c.raw.files {
                if ext_of(key) == "zip" {
                    l.add(c.raw.root.join(rel));
                }
            }
        }
        l.drop_fakes(wanted);
        l.packs = packs;
        l.recall(folders, store);
        Ok(l)
    }

    /// Načte, co se dřív našlo podle obsahu a pořád platí.
    fn recall(&mut self, folders: &[PathBuf], store: &Path) {
        let v: Vec<Alias> = std::fs::read(store.with_file_name("obsah.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        for a in v {
            if folders.iter().any(|f| a.from.starts_with(f)) && stamp(&a.from) == Some(a.stamp) && a.path.is_file() { self.learn(a); }
        }
    }

    fn learn(&mut self, a: Alias) {
        self.alias.entry(a.zip.clone()).or_default().push(Place { path: a.path.clone(), inner: a.inner });
        self.known.push(a);
    }

    fn drop_fakes(&mut self, wanted: &HashSet<String>) {
        let ok = |p: &Path| {
            let mut b = [0; 2];
            // Nečitelný soubor se tu neposuzuje, chybu ohlásí až čtení.
            std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).map_or_else(|e| e.kind() != std::io::ErrorKind::UnexpectedEof, |_| &b == b"PK")
        };
        for (name, places) in self.zips.iter_mut().filter(|x| wanted.contains(x.0)) {
            let (good, bad): (Vec<Place>, Vec<Place>) = std::mem::take(places).into_iter().partition(|p| p.inner.is_some() || ok(&p.path));
            *places = good;
            self.fake_files.extend(bad.iter().map(|p| p.path.clone()));
            if !bad.is_empty() {
                self.fakes.push(name.clone());
            }
        }
        self.zips.retain(|_, v| !v.is_empty());
        self.fakes.sort();
    }

    fn archives(&mut self, packs: &[PathBuf], store: &Path, wanted: &HashSet<String>, p: &Progress) -> Result<()> {
        let next = AtomicUsize::new(0);
        let done = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..4.min(packs.len()) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(f) = packs.get(i).filter(|_| p.check().is_ok()) else { break };
                    let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
                    p.say(tr!("Čtu archiv {name} ({} z {})", "Reading archive {name} ({} of {})", i + 1, packs.len()), -1.0);
                    let dir = archive::spot(store, f);
                    let r = dir.as_ref().map_err(|e| anyhow::anyhow!("{e}")).and_then(|d| archive::zips(f, d, wanted, p));
                    done.lock().unwrap().push((i, name, dir.ok(), r));
                });
            }
        });
        p.check()?;
        let mut done = done.into_inner().unwrap();
        done.sort_by_key(|x| x.0);
        let mut keep = HashSet::new();
        for (_, name, dir, r) in done {
            keep.extend(dir);
            match r {
                Ok(v) => v.into_iter().for_each(|z| self.add(z)),
                Err(e) => self.problems.push(format!("{name}: {e:#}")),
            }
        }
        // Co patřilo archivům, které už ve složkách nejsou, jen zabírá místo.
        for e in std::fs::read_dir(store).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.len() == 40 && n.bytes().all(|b| b.is_ascii_hexdigit()) && !keep.contains(&e.path()) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        Ok(())
    }

    fn walk(&mut self, d: &Path, depth: usize, packs: &mut Vec<PathBuf>, p: &Progress) -> Result<()> {
        p.check()?;
        let Ok(it) = std::fs::read_dir(d) else { return Ok(()) };
        for e in it.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && depth < 8 {
                self.walk(&e.path(), depth + 1, packs, p)?;
            } else if t.is_file() && ext_of(&e.file_name().to_string_lossy()) == "zip" {
                // Velký balík: zipy her leží uvnitř dalšího zipu.
                for (i, n) in nested_zips(&e.path()).unwrap_or_default() {
                    self.zips.entry(n.to_lowercase()).or_default().push(Place { path: e.path(), inner: Some(i) });
                }
                self.add(e.path());
            } else if t.is_file() && archive::is_archive(&e.file_name().to_string_lossy()) {
                packs.push(e.path());
            }
        }
        Ok(())
    }

    fn add(&mut self, p: PathBuf) {
        if let Some(n) = p.file_name() {
            self.zips.entry(n.to_string_lossy().to_lowercase()).or_default().push(Place { path: p.clone(), inner: None });
        }
    }

    pub fn len(&self) -> usize {
        self.zips.len()
    }
    pub fn is_empty(&self) -> bool {
        self.zips.is_empty()
    }
    pub fn has(&self, zip: &str) -> bool {
        self.zips.contains_key(&zip.to_lowercase())
    }
}

/// Mezipaměť obsahu zipů, aby se tentýž zip nečetl pro každou hru znovu.
#[derive(Default)]
pub struct Reader {
    seen: HashMap<Place, Vec<ZipEntry>>,
    /// Seřazené názvy zipů, aby šly rychle najít ty se stejným začátkem.
    names: Option<Vec<String>>,
}

impl Reader {
    pub fn set(&mut self, lib: &Library, g: &Game) -> RomSet {
        let mut s = RomSet::default();
        self.fill(&mut s, lib, g, false);
        // Do balíků se sahá, jen když samostatné zipy nestačí.
        if g.mra.main_rom(&s).is_some_and(|r| !missing_parts(r, &s).is_empty()) {
            self.fill(&mut s, lib, g, true);
        }
        if let Some(r) = g.mra.main_rom(&s).filter(|r| !missing_parts(r, &s).is_empty()) {
            self.renamed(&mut s, lib, r);
        }
        s
    }

    /// Zip s něčím navíc na konci názvu: „hra (1).zip“ z prohlížeče nebo „hra68.zip“ od autora úpravy.
    /// Podle součtu CRC se vezme cokoli. Podle pouhého názvu jen když většina zipu sedí a hra z něj bude celá.
    fn renamed(&mut self, s: &mut RomSet, lib: &Library, r: &Rom) {
        let names = self.names.get_or_insert_with(|| { let mut v: Vec<String> = lib.zips.keys().cloned().collect(); v.sort(); v });
        let (mut found, mut places) = (Vec::new(), Vec::new());
        for z in &r.zips {
            let z = z.to_lowercase();
            places.extend(lib.alias.get(&z).into_iter().flatten().cloned());
            let stem = z.trim_end_matches(".zip");
            if stem.is_empty() { continue }
            let from = names.partition_point(|n| n.as_str() < stem);
            found.extend(names[from..].iter().take_while(|n| n.starts_with(stem)).filter(|n| **n != z && !n[stem.len()..].starts_with(|c: char| c.is_alphabetic())).cloned());
        }
        let by_crc = |x: &crate::mra::Part, e: &ZipEntry| x.crcs.contains(&e.crc) || x.join.contains(&e.crc);
        let mut packs: Vec<Vec<ZipEntry>> = Vec::new();
        places.extend(found.iter().filter_map(|n| lib.zips.get(n)).flatten().cloned());
        for p in &places {
            let v = self.seen.entry(p.clone()).or_insert_with(|| list_zip(p.clone()).unwrap_or_default());
            s.files.extend(v.iter().filter(|e| parts(r).any(|x| by_crc(x, e))).cloned());
            if missing_parts(r, s).is_empty() { return }
            packs.push(v.clone());
        }
        for v in packs {
            let (all, sure) = parts(r).filter(|x| !x.crcs.is_empty()).fold((0, 0), |(a, n), x| (a + 1, n + v.iter().any(|e| by_crc(x, e)) as usize));
            if sure * 2 < all { continue }
            let safe = s.files.len();
            s.files.extend(v);
            if missing_parts(r, s).is_empty() { return }
            s.files.truncate(safe);
        }
    }

    fn fill(&mut self, s: &mut RomSet, lib: &Library, g: &Game, nested: bool) {
        let mut used: Vec<&str> = Vec::new();
        for z in g.mra.roms.iter().flat_map(|r| &r.zips) {
            if used.contains(&z.as_str()) {
                continue;
            }
            used.push(z);
            for p in lib.zips.get(&z.to_lowercase()).into_iter().flatten().filter(|p| p.inner.is_some() == nested) {
                let v = self.seen.entry(p.clone()).or_insert_with(|| list_zip(p.clone()).unwrap_or_default());
                s.files.extend(v.iter().cloned());
            }
        }
    }
}

/// Najde chybějící hry podle součtů CRC ve všech archivech ve složkách, ať se jmenují jakkoli.
/// Co se našlo, uloží, aby to platilo i při dalším načtení.
pub fn by_content(cat: &Catalog, states: &[GameState], lib: &mut Library, folders: &[PathBuf], store: &Path, p: &Progress) -> Result<Looked> {
    let deep = store.with_file_name("obsah");
    let mut look = Looked::default();
    let lost: Vec<&Game> = cat.games.iter().zip(states).filter(|x| matches!(x.1, GameState::Missing { .. })).map(|x| x.0).filter(|g| g.mra.main_rom(&RomSet::default()).is_some_and(|r| !r.zips.is_empty())).collect();
    let needed: HashSet<u32> = lost.iter().filter_map(|g| g.mra.main_rom(&RomSet::default())).flat_map(parts).flat_map(|x| x.crcs.iter().chain(&x.join)).copied().collect();
    let mut places: Vec<(Place, PathBuf)> = lib.zips.values().flatten().filter(|x| folders.iter().any(|f| x.path.starts_with(f))).map(|x| (x.clone(), x.path.clone())).collect();
    places.sort_by(|a, b| (&a.1, a.0.inner).cmp(&(&b.1, b.0.inner)));
    let total = (places.len() + lib.packs.len()).max(1) as f32;
    let mut at: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut hits: Vec<(Place, PathBuf)> = Vec::new();
    let mut note = |x: Place, from: PathBuf| {
        let mut crcs: Vec<u32> = list_zip(x.clone()).unwrap_or_default().iter().map(|e| e.crc).filter(|c| needed.contains(c)).collect();
        crcs.sort_unstable();
        crcs.dedup();
        if crcs.is_empty() { return }
        for c in crcs { at.entry(c).or_default().push(hits.len()); }
        hits.push((x, from));
    };
    let read = |i: usize, f: &Path| {
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        p.say(tr!("Porovnávám obsah: {name} ({} z {total})", "Comparing contents: {name} ({} of {total})", i + 1), i as f32 / total);
    };
    let n = places.len();
    for (i, (x, from)) in places.into_iter().enumerate() {
        p.check()?;
        if x.inner.is_none() { look.archives += 1; }
        read(i, &from);
        note(x, from);
    }
    let mut keep = HashSet::new();
    for (i, f) in lib.packs.iter().enumerate() {
        p.check()?;
        read(n + i, f);
        look.archives += 1;
        match archive::spot(&deep, f).and_then(|d| { keep.insert(d.clone()); std::fs::create_dir_all(&d)?; archive::contents(f, &d, &needed, p) }) {
            Ok(v) => v.into_iter().for_each(|z| note(Place { path: z, inner: None }, f.clone())),
            Err(e) => { p.check()?; look.failed.push(format!("{}: {e:#}", f.file_name().unwrap_or_default().to_string_lossy())) }
        }
    }
    let mut rd = Reader::default();
    for (i, g) in lost.iter().enumerate() {
        p.check()?;
        if i % 50 == 0 { p.say(tr!("Skládám nalezené hry", "Putting the games together"), -1.0); }
        let set = rd.set(lib, g);
        let Some(r) = g.mra.main_rom(&set) else { continue };
        // Stejný archiv mohl před chvílí vyřešit i tuhle hru.
        if missing_parts(r, &set).is_empty() { look.games += 1; continue }
        let mut left: Vec<Vec<usize>> = parts(r).filter(|x| !x.crcs.is_empty() && !x.crcs.iter().any(|c| set.files.iter().any(|f| f.crc == *c)))
            .map(|x| x.crcs.iter().chain(&x.join).filter_map(|c| at.get(c)).flatten().copied().collect()).filter(|v: &Vec<usize>| !v.is_empty()).collect();
        // Vždycky ten archiv, který doplní nejvíc chybějících souborů.
        let mut pick = Vec::new();
        while !left.is_empty() {
            let mut n: BTreeMap<usize, usize> = BTreeMap::new();
            left.iter().for_each(|v| v.iter().collect::<BTreeSet<_>>().into_iter().for_each(|k| *n.entry(*k).or_default() += 1));
            let best = n.iter().max_by_key(|x| (*x.1, std::cmp::Reverse(*x.0))).map(|x| *x.0).unwrap();
            left.retain(|v| !v.contains(&best));
            pick.push(best);
        }
        let zip = r.zips[0].to_lowercase();
        let before = (lib.known.len(), lib.alias.get(&zip).cloned());
        for k in pick {
            let (x, from) = &hits[k];
            let Some(stamp) = stamp(from) else { continue };
            let a = Alias { zip: zip.clone(), path: x.path.clone(), inner: x.inner, from: from.clone(), stamp };
            if !lib.known.contains(&a) { lib.learn(a); }
        }
        let set = rd.set(lib, g);
        if g.mra.main_rom(&set).is_some_and(|r| missing_parts(r, &set).is_empty()) {
            look.games += 1;
        } else {
            lib.known.truncate(before.0);
            match before.1 { Some(v) => { lib.alias.insert(zip, v); } None => { lib.alias.remove(&zip); } }
        }
    }
    close_packs();
    // V mezipaměti zůstane jen to, z čeho se budou hry skládat.
    for e in std::fs::read_dir(&deep).into_iter().flatten().flatten() {
        if !keep.contains(&e.path()) { let _ = std::fs::remove_dir_all(e.path()); }
        else if !lib.known.iter().any(|a| a.path.starts_with(e.path())) { let _ = std::fs::remove_dir_all(e.path().join("zipy")); }
    }
    let file = store.with_file_name("obsah.json");
    let tmp = file.with_extension("cast");
    std::fs::write(&tmp, serde_json::to_vec(&lib.known)?)?;
    std::fs::rename(tmp, file)?;
    Ok(look)
}

#[derive(Clone, Debug, PartialEq)]
pub enum GameState {
    /// Na kartě už je hra celá. True, když jsou i podklady, ze kterých ji jde složit znovu.
    Installed(bool),
    /// Na kartě je, ale ROM má jinou velikost, než jakou má podle popisu mít. Podklady k opravě jsou.
    Outdated { have: u64, want: u64 },
    /// Jde složit, ROM bude mít tolik bajtů.
    Ready(u64),
    /// Nejde složit. `broken`: na kartě ROM je, ale neúplná.
    Missing { zips: Vec<String>, parts: Vec<String>, broken: bool },
}

/// Kde na kartě má hra být.
pub fn game_dir(cfg: &Config, cat: &Catalog, card: Option<&Card>, g: &Game) -> String {
    let core = &cat.cores[g.core];
    let base = card.and_then(|c| {
        let mut dirs: Vec<&str> = c.cores.iter().filter(|x| x.core == Some(g.core)).filter_map(|x| x.path.rsplit_once('/')).map(|x| x.0).collect();
        dirs.sort_by_key(|d| (d.len(), d.to_string()));
        dirs.first().map(|d| d.to_string())
    }).unwrap_or_else(|| core.dest.clone());
    if !g.alternative || base.to_lowercase().ends_with(&cfg.alt_dir.to_lowercase()) {
        return base;
    }
    format!("{base}/{}", cfg.alt_dir)
}

pub fn evaluate(cat: &Catalog, card: Option<&Card>, lib: &Library, p: &Progress) -> Result<Vec<GameState>> {
    // Hra je nainstalovaná, když je u sebe ARC i ROM, ať už leží v kterékoli složce s jádry.
    let mut arcs: HashMap<&str, Vec<&str>> = HashMap::new();
    if let Some(c) = card {
        for key in c.raw.files.keys().filter(|k| k.ends_with(".arc")) {
            let (d, f) = key.rsplit_once('/').unwrap_or(("", key));
            arcs.entry(f).or_default().push(d);
        }
    }
    let mut rd = Reader::default();
    let mut out = Vec::with_capacity(cat.games.len());
    let mut sizes: HashSet<(String, u64)> = HashSet::new();
    let mut short: Vec<(usize, u64)> = Vec::new();
    for (i, g) in cat.games.iter().enumerate() {
        p.check()?;
        if i % 20 == 0 {
            p.say(tr!("Kontroluju hry: {} z {}", "Checking games: {} of {}", i + 1, cat.games.len()), i as f32 / cat.games.len() as f32);
        }
        let rom = format!("{}.rom", g.mra.rom_base(&g.file)).to_lowercase();
        let here = arcs.get(g.mra.arc_file(&g.file).to_lowercase().as_str()).and_then(|ds| ds.iter().find_map(|d| {
            let f = if d.is_empty() { rom.clone() } else { format!("{d}/{rom}") };
            card.unwrap().raw.files.get(&f).map(|x| x.1)
        }));
        let set = rd.set(lib, g);
        if let Some(have) = here {
            let want = g.mra.main_rom(&set).and_then(|r| rom_size(r, &set));
            let broken = g.mra.main_rom(&set).filter(|r| want.is_none() && have <= crate::mra::partial_size(r, &set));
            out.push(match want {
                Some(want) if want != have => GameState::Outdated { have, want },
                None if broken.is_some() => {
                    let r = broken.unwrap();
                    short.push((i, have));
                    GameState::Missing { zips: r.zips.clone(), parts: missing_parts(r, &set), broken: true }
                }
                w => GameState::Installed(w.is_some()),
            });
            sizes.extend(want.map(|w| (rom, w)));
            continue;
        }
        out.push(match g.mra.main_rom(&set) {
            None => GameState::Missing { zips: vec![], parts: vec![tr!("popis neobsahuje ROM", "the description has no ROM")], broken: false },
            Some(r) => {
                let parts = missing_parts(r, &set);
                if parts.is_empty() {
                    GameState::Ready(rom_size(r, &set).unwrap_or(0))
                } else {
                    GameState::Missing { zips: r.zips.clone(), parts, broken: false }
                }
            }
        });
    }
    close_packs();
    // Víc her může sdílet jeden soubor ROM. Stačí, když sedí k jedné z nich.
    for (g, s) in cat.games.iter().zip(&mut out) {
        if let GameState::Outdated { have, .. } = s {
            if sizes.contains(&(format!("{}.rom", g.mra.rom_base(&g.file)).to_lowercase(), *have)) {
                *s = GameState::Installed(true);
            }
        }
    }
    for (i, have) in short {
        if have > 0 && sizes.contains(&(format!("{}.rom", cat.games[i].mra.rom_base(&cat.games[i].file)).to_lowercase(), have)) {
            out[i] = GameState::Installed(false);
        }
    }
    Ok(out)
}

/// Upozornění, že hra je složená i ze souborů jiné verze, než jakou čeká popis.
pub fn other_version(r: &Rom, set: &RomSet) -> Option<String> {
    let v = set.differing(r);
    (!v.is_empty()).then(|| tr!("soubory {} jsou z jiné verze, než jakou čeká popis hry. Nejspíš poběží, jistota to ale není.", "files {} are from a different version than the game description expects. It will probably run, but that is not certain.", v.join(", ")))
}

/// Řádek přehledu chybějících souborů.
#[derive(Clone)]
pub struct Need {
    pub zip: String,
    /// Zip uživatel má, ale nejsou v něm všechny potřebné soubory.
    pub have: bool,
    /// Na kartě je ROM, ale neúplná, takže hra nejspíš nepoběží.
    pub broken: bool,
    pub games: Vec<String>,
    /// Soubory popisů těch her, podle nich se hra pozná i po přejmenování.
    pub files: Vec<String>,
    pub others: Vec<String>,
    pub parts: Vec<String>,
    pub mame: String,
    /// Výrobce a rok.
    pub maker: String,
    pub link: Option<String>,
}

/// Co chybí jedné hře. None, když jí nechybí nic nebo popis žádný zip neuvádí.
pub fn need_of(cfg: &Config, g: &Game, s: &GameState, lib: &Library) -> Option<Need> {
    let GameState::Missing { zips, parts, broken } = s else { return None };
    // Hlavní je první zip, který uživatel nemá; když má všechny, chybí v nich konkrétní soubory.
    // Přednost má zip, o kterém se ví, že v něm některý z chybějících souborů bývá.
    let known: Vec<&String> = zips.iter().filter(|z| parts.iter().any(|p| p.contains(z.as_str()))).collect();
    let main = known.iter().copied().find(|z| !lib.has(z)).or(known.first().copied()).or_else(|| zips.iter().find(|z| !lib.has(z))).or(zips.first())?;
    let set = main.to_lowercase().trim_end_matches(".zip").to_string();
    Some(Need {
        broken: *broken, zip: main.clone(), have: lib.has(main), games: vec![g.mra.title(&g.file)], files: vec![g.file.clone()],
        others: zips.iter().filter(|z| *z != main).cloned().collect(), parts: parts.clone(),
        mame: mame_label(g.mra.mameversion.as_deref().unwrap_or_default()),
        maker: [&g.mra.manufacturer, &g.mra.year].into_iter().flatten().cloned().collect::<Vec<_>>().join(", "),
        link: cfg.free_games.sets.contains(&set).then(|| format!("{}{set}", cfg.free_games.url)),
    })
}

/// Názvy zipů pod sebou, rozdělené podle verze MAME od nejnovější. Pro zkopírování do schránky.
pub fn zip_names(needs: &[&Need]) -> String {
    let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for n in needs {
        by.entry(&n.mame).or_default().push(&n.zip);
    }
    let part = |(v, z): (&&str, &Vec<&str>)| {
        let head = if v.is_empty() { tr!("Bez uvedené verze", "No version given") } else { tr!("Popis podle MAME {v}", "Described for MAME {v}") };
        format!("{head} ({})\r\n{}\r\n", z.len(), z.join("\r\n"))
    };
    by.iter().rev().map(part).collect::<Vec<_>>().join("\r\n")
}

/// Popisy píšou verzi různě: 0282, 277 i 0.245.
fn mame_label(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 3 && v.bytes().all(|b| b.is_ascii_digit()) {
        return format!("0.{}", if v.len() == 4 { v.strip_prefix('0').unwrap_or(v) } else { v });
    }
    v.to_string()
}

/// Chybějící hry seskupené podle hlavního zipu.
pub fn needs(cfg: &Config, cat: &Catalog, states: &[GameState], lib: &Library, alternatives: bool, ignored: &BTreeSet<String>) -> Vec<Need> {
    let mut m: BTreeMap<String, Need> = BTreeMap::new();
    for (g, s) in cat.games.iter().zip(states).filter(|x| (alternatives || !x.0.alternative) && !ignored.contains(&crate::missing::game_key(&x.0.file))) {
        let Some(x) = need_of(cfg, g, s, lib) else { continue };
        let Some(n) = m.get_mut(&x.zip.to_lowercase()) else {
            m.insert(x.zip.to_lowercase(), x);
            continue;
        };
        n.broken |= x.broken;
        n.games.extend(x.games);
        n.files.extend(x.files);
        for (to, from) in [(&mut n.others, x.others), (&mut n.parts, x.parts)] {
            for v in from {
                if !to.contains(&v) {
                    to.push(v);
                }
            }
        }
    }
    m.into_values().collect()
}

/// BIOSy a systémové ROM, které vybraná jádra potřebují a na kartě nejsou.
pub fn missing_system<'a>(cfg: &'a Config, cat: &'a Catalog, card: Option<&Card>, wanted: &dyn Fn(usize) -> bool) -> Vec<(&'a crate::catalog::Core, &'a crate::config::Requirement)> {
    let mut v = Vec::new();
    for r in &cfg.required {
        let Some((i, core)) = cat.cores.iter().enumerate().find(|(i, c)| !c.arcade && c.folder == r.folder && wanted(*i)) else { continue };
        let name = r.file.to_lowercase();
        let have = card.is_some_and(|c| c.raw.files.contains_key(&name)
            || c.cores.iter().filter(|x| x.core == Some(i)).filter_map(|x| x.path.rsplit_once('/'))
                .any(|(d, _)| c.raw.files.contains_key(&format!("{}/{name}", d.to_lowercase()))));
        if !have {
            v.push((core, r));
        }
    }
    v
}


#[cfg(test)]
mod tests {
    #[test]
    fn zip_in_zip() {
        use super::*;
        use crate::mra::{build_rom, Mra};
        use std::io::Write;
        use zip::{write::SimpleFileOptions, CompressionMethod::{Deflated, Stored}, ZipWriter};
        let pack = |files: &[(&str, &[u8])], how| {
            let mut z = ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (n, d) in files {
                z.start_file(*n, SimpleFileOptions::default().compression_method(how)).unwrap();
                z.write_all(d).unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        let dir = std::env::temp_dir().join(format!("cardkit-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pod")).unwrap();
        let (a, b) = (pack(&[("jedna.bin", &[1; 3000])], Deflated), pack(&[("dva.bin", &[2; 5000])], Deflated));
        std::fs::write(dir.join("pod/vse.zip"), pack(&[("sada/hra.zip", &a), ("cti.txt", b"x"), ("sada/BIOS.zip", &b)], Stored)).unwrap();
        std::fs::write(dir.join("dalsi.zip"), pack(&[("bios.zip", &b), ("jina.zip", &a)], Deflated)).unwrap();
        let p = Progress::new(|_, _| {});
        // Totéž v archivech 7z: jedna hra a balík zipů. Vyrobí je tar z Windows.
        let src = dir.join("zdroj.tmp");
        std::fs::create_dir_all(src.join("sada [1]")).unwrap();
        std::fs::create_dir_all(src.join("sam/verze")).unwrap();
        std::fs::write(src.join("sam/jedna.bin"), [1; 3000]).unwrap();
        std::fs::write(src.join("sam/verze/jedna.bin"), [2; 3000]).unwrap();
        std::fs::write(dir.join("stranka.zip"), "<html>").unwrap();
        std::fs::write(src.join("sada [1]/obal.zip"), &a).unwrap();
        std::fs::write(src.join("sada [1]/zbytecny.zip"), &a).unwrap();
        for (n, f) in [("sam.7z", "sam"), ("balik.7z", "sada [1]")] {
            assert!(crate::win::tar().unwrap().args(["--format", "7zip", "-cf"]).arg(dir.join(n)).arg("-C").arg(&src).arg(f).status().unwrap().success());
        }
        std::fs::remove_dir_all(&src).unwrap();
        std::fs::write(dir.join("vadny.rar"), b"tohle neni archiv").unwrap();
        let store = std::env::temp_dir().join(format!("cardkit-test-{}-sklad", std::process::id()));
        std::fs::create_dir_all(store.join("0".repeat(40))).unwrap();
        let want: HashSet<String> = ["hra.zip", "bios.zip", "jina.zip", "sam.zip", "obal.zip", "stranka.zip"].map(String::from).into();
        let lib = Library::scan(&[dir.clone()], None, &store, &want, &p).unwrap();
        assert!(!store.join("0".repeat(40)).exists());
        assert!(lib.problems.len() == 1 && lib.problems[0].starts_with("vadny.rar"), "{:?}", lib.problems);
        assert!(!lib.has("zbytecny.zip") && !lib.has("stranka.zip") && lib.fakes == ["stranka.zip"]);
        let names: Vec<String> = list_zip(lib.zips["sam.zip"][0].clone()).unwrap().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["jedna.bin", "verze/jedna.bin"]);
        assert_eq!(Library::scan(&[dir.clone()], None, &store, &want, &p).unwrap().len(), lib.len());
        assert!(lib.has("hra.zip") && lib.has("bios.zip") && lib.has("jina.zip"));
        for z in ["hra.zip|bios.zip", "jina.zip|bios.zip", "sam.zip|bios.zip", "obal.zip|bios.zip"] {
            let xml = format!("<misterromdescription><name>H</name><rbf>x</rbf><rom index=\"0\" zip=\"{z}\"><part name=\"jedna.bin\"/><part name=\"dva.bin\"/></rom></misterromdescription>");
            let g = Game { file: "h".into(), mra: Mra::parse(xml.as_bytes()).unwrap(), core: 0, alternative: false, system: false };
            let s = Reader::default().set(&lib, &g);
            let r = g.mra.main_rom(&s).unwrap();
            assert_eq!(rom_size(r, &s), Some(8000));
            assert_eq!(build_rom(r, &s).unwrap().0, [vec![1u8; 3000], vec![2; 5000]].concat());
        }
        close_packs();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&store).unwrap();
    }
    #[test]
    fn names_by_version() {
        let n = |zip: &str, mame: &str| super::Need { zip: zip.into(), have: false, broken: false, games: vec![], files: vec![], others: vec![], parts: vec![], mame: mame.into(), maker: String::new(), link: None };
        let v = [n("a.zip", "0.277"), n("b.zip", "0.282"), n("c.zip", "0.282")];
        let t = super::zip_names(&v.iter().collect::<Vec<_>>());
        assert!(t.contains("MAME 0.282 (2)\r\nb.zip\r\nc.zip\r\n\r\n") && t.ends_with("MAME 0.277 (1)\r\na.zip\r\n"), "{t}");
    }
    #[test]
    fn mame_versions() {
        for (a, b) in [("0282", "0.282"), ("277", "0.277"), ("0.245", "0.245"), ("", "")] {
            assert_eq!(super::mame_label(a), b);
        }
    }

    /// Zip s něčím navíc na konci názvu se pozná podle obsahu, cizí zip se stejnými názvy souborů ne.
    #[test]
    fn renamed_zip() {
        use super::*;
        use crate::mra::Mra;
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("cardkit-nazev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = |name: &str, files: &[(&str, &[u8])]| {
            let mut z = zip::ZipWriter::new(std::fs::File::create(dir.join(name)).unwrap());
            for (n, d) in files {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(d).unwrap();
            }
            z.finish().unwrap();
        };
        let crc = |d: &[u8]| { zip("crc.zip", &[("x", d)]); list_zip(Place { path: dir.join("crc.zip"), inner: None }).unwrap()[0].crc };
        let text = format!("<misterromdescription><name>H</name><rom index=\"0\" zip=\"hra.zip\" md5=\"None\"><part name=\"p.1\" crc=\"{:08x}\"/><part name=\"g.1\" crc=\"{:08x}\"/><part name=\"g.2\" crc=\"{:08x}\"/></rom></misterromdescription>", crc(b"program"), crc(b"grafika1"), crc(b"grafika2"));
        std::fs::remove_file(dir.join("crc.zip")).unwrap();
        let g = Game { file: "H.mra".into(), mra: Mra::parse(text.as_bytes()).unwrap(), core: 0, alternative: false, system: false };
        let look = || {
            let lib = Library::scan(&[dir.clone()], None, &dir.join("cache"), &HashSet::from(["hra.zip".to_string()]), &Progress::silent()).unwrap();
            let s = Reader::default().set(&lib, &g);
            let r = g.mra.main_rom(&s).unwrap();
            (missing_parts(r, &s).len(), s.differing(r))
        };
        zip("hrabe.zip", &[("p.1", b"program"), ("g.1", b"grafika1"), ("g.2", b"grafika2")]);
        zip("hra2.zip", &[("p.1", b"jine"), ("g.1", b"jina"), ("g.2", b"jina2")]);
        assert_eq!(look(), (3, vec![]));
        zip("hra68.zip", &[("p.1", b"novejsi"), ("gfx1", b"grafika1"), ("gfx2", b"grafika2")]);
        assert_eq!(look(), (0, vec!["p.1".to_string()]));
        zip("hra (1).zip", &[("p.1", b"program")]);
        assert_eq!(look(), (0, vec![]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Hledání podle obsahu: jiný název zipu, 7z s podsložkou, hra složená ze dvou archivů a paměť pro příště.
    #[test]
    fn finds_by_content() {
        use super::*;
        use crate::mra::Mra;
        use std::io::Write;
        let top = std::env::temp_dir().join(format!("cardkit-obsah-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (dir, store) = (top.join("hry"), top.join("cache/archivy"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        let zip = |name: &str, files: &[(&str, &[u8])]| {
            let mut z = zip::ZipWriter::new(std::fs::File::create(dir.join(name)).unwrap());
            for (n, d) in files {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(d).unwrap();
            }
            z.finish().unwrap();
        };
        let crc = |d: &str| { zip("crc.zip", &[("x", d.as_bytes())]); list_zip(Place { path: dir.join("crc.zip"), inner: None }).unwrap()[0].crc };
        let game = |set: &str, want: &[&str]| {
            let x: String = want.iter().enumerate().map(|(i, d)| format!("<part name=\"{set}.{i}\" crc=\"{:08x}\"/>", crc(d))).collect();
            let t = format!("<misterromdescription><name>{set}</name><rom index=\"0\" zip=\"{set}.zip\" md5=\"None\">{x}</rom></misterromdescription>");
            Game { file: format!("{set}.mra"), mra: Mra::parse(t.as_bytes()).unwrap(), core: 0, alternative: false, system: false }
        };
        let games = vec![game("aa", &["a0", "a1"]), game("bb", &["b0", "b1", "b2"]), game("cc", &["c0", "c1"]), game("dd", &["d0", "d1", "d2"])];
        std::fs::remove_file(dir.join("crc.zip")).unwrap();
        // aa: úplně jiný název. bb: 7z se složkou a jednou novější částí. cc: ze dvou archivů. dd: jen jeden soubor ze tří.
        zip("Moje oblibena.zip", &[("x", b"a0"), ("y", b"a1")]);
        zip("prvni.zip", &[("x", b"c0"), ("z", b"d0")]);
        let src = top.join("zdroj/slozka");
        std::fs::create_dir_all(&src).unwrap();
        for (n, d) in [("bb.0", "b0"), ("bb.1", "b1"), ("bb.2", "novejsi"), ("jiny.bin", "c1")] { std::fs::write(src.join(n), d).unwrap(); }
        let ok = crate::win::tar().unwrap().args(["-a", "-cf"]).arg(dir.join("neco.7z")).arg("-C").arg(top.join("zdroj")).arg("slozka").status().unwrap();
        assert!(ok.success());
        let cat = Catalog { board: crate::config::Board::SiDi, cores: vec![], menu: None, firmware: None, games, known: HashMap::new(), known_firmware: HashMap::new(), notes: vec![], info: vec![], complete: true };
        let (p, wanted) = (Progress::silent(), Library::wanted(&cat));
        let scan = || Library::scan(&[dir.clone()], None, &store, &wanted, &p).unwrap();
        let ready = |l: &Library| evaluate(&cat, None, l, &p).unwrap().iter().map(|s| matches!(s, GameState::Ready(_))).collect::<Vec<_>>();
        let mut lib = scan();
        assert_eq!(ready(&lib), [false; 4]);
        for _ in 0..2 {
            let states = evaluate(&cat, None, &lib, &p).unwrap();
            let look = by_content(&cat, &states, &mut lib, &[dir.clone()], &store, &p).unwrap();
            assert_eq!((look.archives, look.failed.len()), (3, 0));
            assert_eq!(ready(&lib), [true, true, true, false]);
            // Platí i po novém načtení.
            lib = scan();
            assert_eq!(ready(&lib), [true, true, true, false]);
        }
        let set = Reader::default().set(&lib, &cat.games[1]);
        let r = cat.games[1].mra.main_rom(&set).unwrap();
        assert_eq!(set.differing(r), ["bb.2"]);
        assert_eq!(crate::mra::build_rom(r, &set).unwrap().0, b"b0b1novejsi");
        std::fs::remove_file(dir.join("neco.7z")).unwrap();
        assert_eq!(ready(&scan()), [true, false, false, false]);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
