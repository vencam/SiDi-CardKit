//! Plán změn a jeho provedení. Nic se nepřepíše ani nesmaže bez ověřené zálohy v počítači.
use crate::card::{Card, Status};
use crate::catalog::{Catalog, Content};
use crate::config::Config;
use crate::games::{game_dir, GameState, Library, Reader};
use crate::github::{git_sha, git_sha_file, Hub};
use crate::import::{Copy, From};
use crate::mra::{build_rom, close_packs, open_zip};
use crate::{human_size, tr, win, Progress};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FirmwareChoice {
    None,
    Latest,
    Step,
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub cores: HashSet<usize>,
    pub menu: bool,
    pub firmware: FirmwareChoice,
    /// Založit mist.ini, když chybí: Some(true) pro televizi 15 kHz, Some(false) pro monitor VGA.
    pub ini: Option<bool>,
    pub games: HashSet<usize>,
    pub copies: Vec<Copy>,
}

impl Default for Selection {
    fn default() -> Self {
        Selection { cores: HashSet::new(), menu: false, firmware: FirmwareChoice::None, ini: None, games: HashSet::new(), copies: vec![] }
    }
}

#[derive(Clone, Debug)]
pub enum Data {
    Content(Content),
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct Write {
    pub dest: String,
    pub data: Data,
    pub hidden: bool,
    /// Starší soubor s jiným názvem, který tenhle nahrazuje.
    pub replaces: Option<String>,
    pub overwrites: bool,
}

impl Write {
    pub fn size(&self) -> u64 {
        match &self.data { Data::Content(c) => c.size(), Data::Bytes(b) => b.len() as u64 }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Plan {
    pub writes: Vec<Write>,
    pub games: Vec<(usize, String)>,
    /// Kolik z těch her se jen obnovuje, protože se mění jejich jádro.
    pub refreshed: usize,
    /// Záznamy her, které mají v repozitáři nový název: (hra, starý soubor ARC).
    pub renamed: Vec<(usize, String)>,
    pub game_bytes: u64,
    pub copies: Vec<Copy>,
    /// Složky s jádry, které musí mít systémový atribut, jinak je menu neukáže.
    pub system_dirs: BTreeSet<String>,
    pub notes: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty() && self.games.is_empty() && self.copies.is_empty() && self.system_dirs.is_empty()
    }
    pub fn bytes(&self) -> u64 {
        self.writes.iter().map(Write::size).sum::<u64>() + self.game_bytes + self.copies.iter().map(|c| c.size).sum::<u64>()
    }
}

/// Když je v názvu souboru datum, dostane nová verze nové datum. Jinak název zůstává.
fn new_name(path: &str, date: Option<u32>) -> String {
    let (dir, file) = path.rsplit_once('/').map_or(("", path), |x| x);
    let Some(d) = date else { return path.to_string() };
    let b = file.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let n = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n == 6 || n == 8 {
                let new = if n == 6 { format!("{d:06}") } else { format!("20{d:06}") };
                let f = format!("{}{new}{}", &file[..i], &file[i + n..]);
                return if dir.is_empty() { f } else { format!("{dir}/{f}") };
            }
            i += n;
        } else {
            i += 1;
        }
    }
    path.to_string()
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |x| x.0)
}

pub fn make(cfg: &Config, cat: &Catalog, card: &Card, states: &[GameState], sel: &Selection) -> Plan {
    let root = &card.raw.root;
    let mut pl = Plan::default();
    let mut taken: HashSet<String> = HashSet::new();
    let mut put = |pl: &mut Plan, dest: String, data: Data, hidden: bool, replaces: Option<String>| {
        if taken.insert(dest.to_lowercase()) {
            let overwrites = root.join(&dest).exists();
            pl.writes.push(Write { dest, data, hidden, replaces, overwrites });
        }
    };

    if sel.menu {
        if let (Some((f, b)), true) = (&cat.menu, card.menu_ok != Some(true)) {
            put(&mut pl, f.clone(), Data::Content(Content::Remote(b.clone())), true, None);
        }
    }
    if let Some(fw) = &cat.firmware {
        let b = match sel.firmware {
            FirmwareChoice::Latest => Some(&fw.blob),
            FirmwareChoice::Step => fw.step.as_ref().map(|s| &s.1),
            FirmwareChoice::None => None,
        };
        if let Some(b) = b.filter(|b| card.raw.shas.get("firmware.upg") != Some(&b.sha)) {
            put(&mut pl, "firmware.upg".into(), Data::Content(Content::Remote(b.clone())), false, None);
        }
    }
    if let Some(tv) = sel.ini {
        if !root.join("mist.ini").exists() {
            let text = format!("[mist]\r\n; 1 = 15 kHz TV / RGB SCART, 0 = VGA\r\nscandoubler_disable={}\r\n", tv as u8);
            put(&mut pl, "mist.ini".into(), Data::Bytes(text.into_bytes()), false, None);
        }
    }

    let mut cores: Vec<usize> = sel.cores.iter().copied().collect();
    cores.sort();
    let mut placed: Vec<(usize, String)> = Vec::new(); // kde po provedení plánu jádra budou
    let mut updated: HashSet<usize> = HashSet::new();
    for i in cores {
        let c = &cat.cores[i];
        let mut any = false;
        for x in card.cores.iter().filter(|x| x.core == Some(i)) {
            any = true;
            if x.status == Status::Current {
                placed.push((i, x.path.clone()));
                continue;
            }
            let dest = new_name(&x.path, c.date);
            let old = (!dest.eq_ignore_ascii_case(&x.path)).then(|| x.path.clone());
            updated.insert(i);
            put(&mut pl, dest.clone(), Data::Content(c.rbf.clone()), false, old);
            placed.push((i, dest));
        }
        if !any {
            let dest = format!("{}/{}", c.dest, c.file);
            put(&mut pl, dest.clone(), Data::Content(c.rbf.clone()), c.arcade && has_games(cat, i), None);
            placed.push((i, dest));
        }
        let dir = parent(&placed.last().unwrap().1).to_string();
        for s in &c.support {
            let (have, dest) = support_spot(cfg, root, &dir, &s.name);
            match have {
                None => put(&mut pl, dest, Data::Content(Content::Remote(s.blob.clone())), false, None),
                Some(d) => {
                    if cfg.only_if_missing.contains(&s.blob.ext()) {
                        continue; // disky a diskety si uživatel mění, nikdy je nepřepisovat
                    }
                    let Some(sha) = card.raw.shas.get(&d.to_lowercase()) else { continue };
                    if *sha == s.blob.sha {
                        continue;
                    }
                    if cat.known.contains_key(sha) {
                        put(&mut pl, d, Data::Content(Content::Remote(s.blob.clone())), false, None);
                    } else {
                        pl.notes.push(tr!("{d}: máš vlastní verzi, zůstane beze změny.", "{d}: you have your own version, it stays unchanged."));
                    }
                }
            }
        }
    }

    // Nové jádro může čekat jinak složenou ROM, proto se s ním obnoví i jeho hry.
    let mut games: Vec<usize> = sel.games.iter().copied().collect();
    let mut stale = Vec::new();
    let mut lost = if updated.is_empty() { vec![] } else { unlisted(cat, card) };
    for (i, (g, s)) in cat.games.iter().zip(states).enumerate() {
        if sel.games.contains(&i) || !updated.contains(&g.core) {
            continue;
        }
        let dir = game_dir(cfg, cat, Some(card), g);
        if !root.join(&dir).join(g.mra.arc_file(&g.file)).exists() {
            // Hra může být na kartě pod starším názvem se stejným souborem ROM.
            let old = lost.iter().position(|(rel, name, _)| parent(rel).eq_ignore_ascii_case(&dir) && name.eq_ignore_ascii_case(&g.mra.rom_base(&g.file)));
            if let Some(k) = old {
                let rel = lost.remove(k).0;
                if matches!(s, GameState::Ready(_)) {
                    pl.renamed.push((i, rel));
                    games.push(i);
                    pl.refreshed += 1;
                } else {
                    stale.push(g.mra.title(&g.file));
                }
            }
            continue;
        }
        match s {
            GameState::Installed(true) | GameState::Outdated { .. } => {
                games.push(i);
                pl.refreshed += 1;
            }
            GameState::Installed(false) => stale.push(g.mra.title(&g.file)),
            _ => {}
        }
    }
    if !stale.is_empty() {
        pl.notes.push(tr!("Mění se jádro, ale chybí zipy k obnovení ROM. Když hra po aktualizaci nepůjde, vrať jádro ze zálohy, nebo doplň zip: {}", "The core changes but the zips needed to rebuild the ROM are missing. If a game stops working, restore the core from the backup or supply the zip: {}", stale.join(", ")));
    }
    lost.retain(|(rel, _, rbf)| placed.iter().any(|(i, p)| updated.contains(i) && parent(p).eq_ignore_ascii_case(parent(rel)) && stem(p).eq_ignore_ascii_case(rbf)));
    if !lost.is_empty() {
        let names: Vec<_> = lost.iter().map(|x| stem(&x.0)).collect();
        pl.notes.push(tr!("Tyhle hry používají aktualizované jádro, ale v repozitáři už nejsou, takže je obnovit nejde: {}", "These games use an updated core but are no longer in the repository, so they cannot be refreshed: {}", names.join(", ")));
    }
    // Hlavní verze napřed: když víc her sdílí jeden soubor ROM, má přednost.
    games.sort_by_key(|i| (cat.games[*i].alternative, *i));
    for gi in games {
        let g = &cat.games[gi];
        let dir = game_dir(cfg, cat, Some(card), g);
        // ARC hledá jádro ve vlastní složce, takže tam musí být.
        let near = |p: &str| parent(p).eq_ignore_ascii_case(&dir);
        let there = placed.iter().any(|(i, p)| *i == g.core && near(p)) || card.cores.iter().any(|x| x.core == Some(g.core) && near(&x.path));
        if !there {
            let c = &cat.cores[g.core];
            let dest = format!("{dir}/{}", c.file);
            put(&mut pl, dest.clone(), Data::Content(c.rbf.clone()), c.arcade, None);
            placed.push((g.core, dest));
        }
        pl.game_bytes += match states.get(gi) {
            Some(GameState::Ready(n)) => *n,
            Some(GameState::Outdated { have, want }) => want.saturating_sub(*have),
            _ => 0,
        };
        pl.games.push((gi, dir));
    }
    pl.copies = sel.copies.clone();
    // Soubory z jednoho archivu 7z nebo rar za sebou, aby se rozbaloval jen jednou.
    pl.copies.sort_by_cached_key(|c| match &c.from { From::Packed { archive, .. } => Some(archive.clone()), _ => None });

    let mut dirs: BTreeSet<String> = card.raw.hidden_dirs.iter().cloned().collect();
    for d in pl.writes.iter().filter(|w| w.dest.to_lowercase().ends_with(".rbf")).map(|w| w.dest.as_str()) {
        let mut d = parent(d);
        while !d.is_empty() {
            dirs.insert(d.to_string());
            d = parent(d);
        }
    }
    dirs.retain(|d| !win::is_system(&root.join(d)));
    pl.system_dirs = dirs;
    pl
}

/// Kde soubor jádra na kartě leží a kam patří, když chybí.
pub fn support_spot(cfg: &Config, root: &Path, dir: &str, name: &str) -> (Option<String>, String) {
    let mapped = cfg.support_dest.get(&name.to_lowercase()).map(|d| format!("{d}/{name}"));
    let near = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
    let have = [mapped.clone(), Some(name.to_string()), Some(near)].into_iter().flatten().find(|d| root.join(d).exists());
    (have, mapped.unwrap_or_else(|| name.to_string()))
}

fn stem(p: &str) -> &str {
    let f = p.rsplit('/').next().unwrap_or(p);
    f.rsplit_once('.').map_or(f, |x| x.0)
}

/// ARC soubory, které repozitář nezná: (cesta, název ROM, jádro).
fn unlisted(cat: &Catalog, card: &Card) -> Vec<(String, String, String)> {
    let known: HashSet<String> = cat.games.iter().map(|g| g.mra.arc_file(&g.file).to_lowercase()).collect();
    let mut out = Vec::new();
    for (key, (rel, _)) in card.raw.files.iter().filter(|(k, _)| k.ends_with(".arc")) {
        if known.contains(key.rsplit('/').next().unwrap()) {
            continue;
        }
        let Ok(b) = std::fs::read(card.raw.root.join(rel)) else { continue };
        let text = String::from_utf8_lossy(&b).into_owned();
        let get = |k: &str| text.lines().find_map(|l| l.trim().split_once('=').filter(|x| x.0.trim().eq_ignore_ascii_case(k)).map(|x| x.1.trim().trim_matches('"').to_string()));
        if let (Some(name), Some(rbf)) = (get("NAME"), get("RBF")) {
            out.push((rel.clone(), name, rbf));
        }
    }
    out.sort();
    out
}

pub fn has_games(cat: &Catalog, core: usize) -> bool {
    cat.games.iter().any(|g| g.core == core)
}

#[derive(Default, Debug, Clone)]
pub struct Report {
    pub written: usize,
    pub games: usize,
    pub copied: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub backup: Option<PathBuf>,
    pub cancelled: bool,
}

struct Writer<'a> {
    root: &'a Path,
    backup: PathBuf,
    used_backup: bool,
}

impl Writer<'_> {
    /// Cíl musí zůstat uvnitř karty.
    fn target(&self, rel: &str) -> Result<PathBuf> {
        if rel.split('/').any(|s| s.is_empty() || s == "." || s == ".." || s.contains(['\\', ':'])) {
            bail!("{}", tr!("nepovolená cesta {rel}", "path not allowed: {rel}"));
        }
        Ok(self.root.join(rel.replace('/', "\\")))
    }

    fn save_old(&mut self, rel: &str) -> Result<()> {
        let from = self.target(rel)?;
        if !from.exists() {
            return Ok(());
        }
        let to = self.backup.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::copy(&from, &to).with_context(|| tr!("nejde zálohovat {rel}", "cannot back up {rel}"))?;
        if git_sha_file(&from)? != git_sha_file(&to)? {
            bail!("{}", tr!("záloha {rel} neodpovídá originálu", "the backup of {rel} does not match the original"));
        }
        self.used_backup = true;
        Ok(())
    }

    /// Odebere soubor nahrazený novým názvem. Bez ověřené zálohy ho nesmaže.
    fn retire(&mut self, rel: &str) -> Result<()> {
        self.save_old(rel)?;
        let f = self.target(rel)?;
        win::clear_readonly(&f);
        Ok(std::fs::remove_file(f)?)
    }

    /// Zapíše jen tehdy, když na kartě není totéž.
    fn put_bytes(&mut self, rel: &str, data: &[u8], p: &Progress) -> Result<()> {
        let sha = git_sha(data);
        let to = self.target(rel)?;
        if std::fs::metadata(&to).is_ok_and(|m| m.len() == data.len() as u64) && git_sha_file(&to)? == sha {
            return Ok(());
        }
        self.put(rel, &mut &data[..], data.len() as u64, Some(&sha), false, p)
    }

    /// Zapíše vedle, ověří a teprve pak nahradí původní soubor.
    fn put(&mut self, rel: &str, src: &mut dyn Read, size: u64, sha: Option<&str>, hidden: bool, p: &Progress) -> Result<()> {
        let to = self.target(rel)?;
        std::fs::create_dir_all(to.parent().unwrap())?;
        let tmp = to.with_file_name(format!("~cardkit{}.tmp", std::process::id()));
        let res = (|| -> Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            let mut buf = vec![0u8; 1 << 20];
            let mut n = 0u64;
            loop {
                p.check()?;
                let k = src.read(&mut buf)?;
                if k == 0 {
                    break;
                }
                f.write_all(&buf[..k])?;
                n += k as u64;
            }
            f.sync_all()?;
            drop(f);
            if n != size || std::fs::metadata(&tmp)?.len() != size {
                bail!("{}", tr!("zapsala se jen část souboru", "only part of the file was written"));
            }
            if let Some(s) = sha {
                if git_sha_file(&tmp)? != s {
                    bail!("{}", tr!("po zápisu nesouhlasí kontrolní součet, karta může být vadná", "checksum mismatch after writing, the card may be faulty"));
                }
            }
            let old = win::attributes(&to).unwrap_or(0) & (win::HIDDEN | win::SYSTEM);
            self.save_old(rel)?;
            win::clear_readonly(&to);
            std::fs::rename(&tmp, &to)?;
            let add = old | if hidden { win::HIDDEN } else { 0 };
            if add != 0 {
                win::add_attributes(&to, add)?;
            }
            Ok(())
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res.with_context(|| tr!("nejde zapsat {rel}", "cannot write {rel}"))
    }
}

/// Uloží jeden soubor do kořene karty, stejně bezpečně jako ostatní zápisy.
pub fn put_file(cfg_data: &Path, root: &Path, name: &str, file: &Path, sha: &str, p: &Progress) -> Result<()> {
    if !root.is_dir() {
        bail!("{}", tr!("Karta už není připojená.", "The card is no longer connected."));
    }
    let size = file.metadata()?.len();
    let (_, free) = win::free_space(root);
    if free < size + (8 << 20) {
        bail!("{}", tr!("Na kartě není dost místa: je potřeba {}, volných je {}.", "Not enough space on the card: {} needed, {} free.", human_size(size), human_size(free)));
    }
    p.say(tr!("Zapisuju {name}", "Writing {name}"), -1.0);
    let mut w = Writer { root, backup: cfg_data.join("backup").join(win::timestamp()), used_backup: false };
    w.put(name, &mut std::fs::File::open(file)?, size, Some(sha), false, p)
}

/// Výsledek mazání z karty.
#[derive(Default, Debug)]
pub struct Removed {
    pub files: usize,
    pub bytes: u64,
    pub errors: Vec<String>,
    pub backup: Option<PathBuf>,
    pub cancelled: bool,
}

/// Smaže soubory z karty. Každý se nejdřív zkopíruje do zálohy v počítači a kopie se ověří.
pub fn remove(cfg_data: &Path, root: &Path, files: &[(String, u64)], p: &Progress) -> Result<Removed> {
    if !root.is_dir() {
        bail!("{}", tr!("Karta už není připojená.", "The card is no longer connected."));
    }
    let all: u64 = files.iter().map(|f| f.1).sum();
    std::fs::create_dir_all(cfg_data)?;
    let free = win::free_space(cfg_data).1;
    if free < all + (1 << 30) {
        bail!("{}", tr!("V počítači není dost místa na zálohu: je potřeba {}, volných je {}. Nic se nesmazalo.", "Not enough space on this computer for the backup: {} needed, {} free. Nothing was deleted.", human_size(all + (1 << 30)), human_size(free)));
    }
    let mut w = Writer { root, backup: cfg_data.join("backup").join(format!("{} smazano", win::timestamp())), used_backup: false };
    let (mut rep, mut done) = (Removed::default(), 0u64);
    for (rel, size) in files {
        if p.check().is_err() { rep.cancelled = true; break }
        p.say(tr!("Zálohuju a mažu {rel}", "Backing up and deleting {rel}"), done as f32 / all.max(1) as f32);
        done += size;
        match w.retire(rel) {
            Ok(()) => { rep.files += 1; rep.bytes += size; }
            Err(_) if !root.is_dir() => { rep.errors.push(tr!("Karta byla odpojena, zbytek se nesmazal.", "The card was removed, the rest was not deleted.")); break }
            Err(e) => { rep.errors.push(format!("{rel}: {e:#}")); continue }
        }
        // Prázdná podsložka po hře na CD. Neprázdnou Windows smazat nedovolí, složky s jádry se nechávají.
        let mut d = parent(rel);
        while d.contains('/') && !["arcade", "computer", "console"].contains(&d.split('/').next().unwrap().to_lowercase().as_str()) {
            if std::fs::remove_dir(w.target(d)?).is_err() { break }
            d = parent(d);
        }
    }
    rep.backup = w.used_backup.then(|| w.backup.clone());
    Ok(rep)
}

pub fn execute(cfg_data: &Path, hub: &Hub, cat: &Catalog, card: &Card, lib: &Library, pl: &Plan, p: &Progress) -> Result<Report> {
    let mut rep = Report::default();
    let root = &card.raw.root;
    if !root.is_dir() {
        bail!("{}", tr!("Karta už není připojená.", "The card is no longer connected."));
    }
    // Nejdřív všechno stáhnout, na kartu se sahá, až když je co zapsat.
    let blobs: Vec<_> = pl.writes.iter().filter_map(|w| match &w.data {
        Data::Content(Content::Remote(b)) => Some(b.clone()),
        _ => None,
    }).collect();
    let got = hub.fetch_all(&blobs, &tr!("Stahuju", "Downloading"), p);
    p.check()?;
    let failed: HashSet<String> = blobs.iter().zip(&got).filter(|x| x.1.is_err()).map(|x| x.0.sha.clone()).collect();
    let mut got = got.into_iter();
    let (_, free) = win::free_space(root);
    let need = pl.bytes() + (8 << 20);
    if free < need {
        bail!("{}", tr!("Na kartě není dost místa: je potřeba {}, volných je {}.", "Not enough space on the card: {} needed, {} free.", human_size(need), human_size(free)));
    }

    let mut w = Writer { root, backup: cfg_data.join("backup").join(win::timestamp()), used_backup: false };
    let total = (pl.writes.len() + pl.games.len() + pl.copies.len()).max(1) as f32;
    let mut step = 0f32;
    let gone = |rep: &mut Report| {
        if root.is_dir() {
            return false;
        }
        rep.errors.push(tr!("Karta byla odpojena, zápis skončil předčasně.", "The card was removed, writing stopped early."));
        true
    };
    let result = (|| -> Result<()> {
        // Hry jdou před jádry: přerušený zápis pak při dalším spuštění dokončí obojí.
        let mut rd = Reader::default();
        let mut made: HashMap<String, (String, String)> = HashMap::new();
        for (gi, dir) in &pl.games {
            p.check()?;
            let g = &cat.games[*gi];
            let title = g.mra.title(&g.file);
            if failed.contains(cat.cores[g.core].rbf.sha()) {
                rep.errors.push(tr!("{title}: jádro se nepodařilo stáhnout, hra zůstala beze změny.", "{title}: the core could not be downloaded, the game was left unchanged."));
                continue;
            }
            p.say(tr!("Skládám hru {title}", "Building game {title}"), step / total);
            step += 1.0;
            let done = (|| -> Result<Option<String>> {
                let set = rd.set(lib, g);
                let r = g.mra.main_rom(&set).with_context(|| tr!("popis neobsahuje ROM", "the description has no ROM"))?;
                let (rom, warn) = build_rom(r, &set)?;
                let warn = warn.or_else(|| crate::games::other_version(r, &set));
                let base = g.mra.rom_base(&g.file);
                let file = format!("{dir}/{base}.rom");
                let sha = git_sha(&rom);
                if let Some((_, other)) = made.get(&file.to_lowercase()).filter(|x| x.0 != sha) {
                    return Ok(Some(tr!("používá stejný soubor {base}.rom jako {other}, zůstala beze změny", "uses the same file {base}.rom as {other}, left unchanged")));
                }
                w.put_bytes(&file, &rom, p)?;
                made.insert(file.to_lowercase(), (sha, title.clone()));
                // Paměť hry může obsahovat uložené rekordy, existující se nepřepisuje.
                let ram = format!("{dir}/{base}.ram");
                if let Some(n) = g.mra.nvram_rom().filter(|_| !root.join(&ram).exists()) {
                    if let Ok((d, _)) = build_rom(n, &set) {
                        w.put_bytes(&ram, &d, p)?;
                    }
                }
                let arc = g.mra.arc(&base, rbf_name(cat, card, pl, g.core, dir, &g.mra.core().unwrap_or_default()).as_deref());
                w.put_bytes(&format!("{dir}/{}", g.mra.arc_file(&g.file)), arc.as_bytes(), p)?;
                if let Some((_, old)) = pl.renamed.iter().find(|x| x.0 == *gi) {
                    w.retire(old)?;
                }
                Ok(warn)
            })();
            match done {
                Ok(warn) => {
                    rep.games += 1;
                    rep.warnings.extend(warn.map(|x| format!("{title}: {x}")));
                }
                Err(e) => {
                    p.check()?;
                    rep.errors.push(format!("{title}: {e:#}"));
                    if gone(&mut rep) { return Ok(()); }
                }
            }
        }
        for x in &pl.writes {
            let file = match &x.data {
                Data::Content(Content::Remote(_)) => got.next().unwrap(),
                Data::Content(Content::Local { path, .. }) => Ok(path.clone()),
                Data::Bytes(_) => Ok(PathBuf::new()),
            };
            p.check()?;
            p.say(tr!("Zapisuju {}", "Writing {}", x.dest), step / total);
            step += 1.0;
            let done = file.and_then(|f| {
                match &x.data {
                    Data::Bytes(b) => w.put(&x.dest, &mut &b[..], b.len() as u64, Some(&git_sha(b)), x.hidden, p)?,
                    Data::Content(c) => w.put(&x.dest, &mut std::fs::File::open(f)?, c.size(), Some(c.sha()), x.hidden, p)?,
                }
                if let Some(old) = &x.replaces {
                    w.retire(old)?;
                }
                Ok(())
            });
            match done {
                Ok(()) => rep.written += 1,
                Err(e) => {
                    p.check()?;
                    rep.errors.push(format!("{e:#}"));
                    if gone(&mut rep) { return Ok(()); }
                }
            }
        }
        for d in &pl.system_dirs {
            let dir = w.target(d)?;
            if dir.is_dir() {
                if let Err(e) = win::add_attributes(&dir, win::SYSTEM) {
                    rep.errors.push(tr!("{d}: nejde nastavit systémový atribut ({e})", "{d}: cannot set the system attribute ({e})"));
                }
            }
        }
        let store = cfg_data.join("cache").join("hry");
        let mut open: Option<(PathBuf, std::result::Result<HashMap<String, PathBuf>, String>)> = None;
        for Copy { from, rel, size } in &pl.copies {
            p.check()?;
            p.say(tr!("Kopíruju {rel}", "Copying {rel}"), step / total);
            step += 1.0;
            let done = (|| -> Result<()> {
                if root.join(rel).exists() {
                    return Ok(());
                }
                let file = match from {
                    From::File(f) => f.clone(),
                    From::Zip(e) => {
                        let mut z = open_zip(&e.zip)?;
                        let mut f = z.by_index(e.index)?;
                        return w.put(rel, &mut f, *size, None, false, p);
                    }
                    From::Packed { archive, name } => {
                        if open.as_ref().is_none_or(|o| o.0 != **archive) {
                            let _ = std::fs::remove_dir_all(&store);
                            p.say(tr!("Rozbaluju {}", "Unpacking {}", archive.file_name().unwrap_or_default().to_string_lossy()), step / total);
                            let names: Vec<String> = pl.copies.iter().filter_map(|c| match &c.from { From::Packed { archive: a, name } if a == archive => Some(name.clone()), _ => None }).collect();
                            open = Some((archive.to_path_buf(), crate::archive::take(archive, &names, &store, p).map_err(|e| format!("{e:#}"))));
                        }
                        match &open.as_ref().unwrap().1 {
                            Ok(m) => m.get(name).with_context(|| tr!("{name} se nepodařilo rozbalit", "{name} could not be unpacked"))?.clone(),
                            Err(e) => bail!("{}: {e}", archive.display()),
                        }
                    }
                };
                w.put(rel, &mut std::fs::File::open(file)?, *size, None, false, p)
            })();
            match done {
                Ok(()) => rep.copied += 1,
                Err(e) => {
                    p.check()?;
                    rep.errors.push(format!("{e:#}"));
                    if gone(&mut rep) { return Ok(()); }
                }
            }
        }
        Ok(())
    })();
    close_packs();
    let _ = std::fs::remove_dir_all(cfg_data.join("cache").join("hry"));
    if w.used_backup {
        rep.backup = Some(w.backup.clone());
    }
    if let Err(e) = result {
        if p.check().is_err() {
            rep.cancelled = true;
        } else {
            rep.errors.push(format!("{e:#}"));
        }
    }
    Ok(rep)
}

/// Název jádra pro ARC, jen když se soubor na kartě jmenuje jinak, než uvádí popis hry.
fn rbf_name(cat: &Catalog, card: &Card, pl: &Plan, core: usize, dir: &str, wanted: &str) -> Option<String> {
    let c = &cat.cores[core];
    let here = |p: &str| parent(p).eq_ignore_ascii_case(dir);
    let planned = pl.writes.iter().find(|w| here(&w.dest) && matches!(&w.data, Data::Content(x) if *x == c.rbf)).map(|w| w.dest.as_str());
    let path = planned.or_else(|| card.cores.iter().find(|x| x.core == Some(core) && here(&x.path)).map(|x| x.path.as_str()))?;
    let file = path.rsplit('/').next()?;
    let stem = file.rsplit_once('.').map_or(file, |x| x.0);
    (!stem.eq_ignore_ascii_case(wanted)).then(|| stem.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renames_only_dated() {
        assert_eq!(new_name("Computer/C64_SiDi_230106.rbf", Some(240816)), "Computer/C64_SiDi_240816.rbf");
        assert_eq!(new_name("jtkiwi_SiDi_20231026.rbf", Some(240101)), "jtkiwi_SiDi_20240101.rbf");
        assert_eq!(new_name("Arcade/1942.rbf", Some(240816)), "Arcade/1942.rbf");
        assert_eq!(new_name("Computer/Commodore C64.rbf", Some(240816)), "Computer/Commodore C64.rbf");
    }
    #[test]
    fn stays_on_card() {
        let w = Writer { root: Path::new("X:\\"), backup: PathBuf::new(), used_backup: false };
        for bad in ["../a", "a/../../b", "C:/x", "a//b", "a\\..\\b"] {
            assert!(w.target(bad).is_err(), "{bad}");
        }
        assert!(w.target("Arcade/x.rom").is_ok());
    }
}
