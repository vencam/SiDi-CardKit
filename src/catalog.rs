//! Katalog: co je v repozitářích nejnovější pro zvolenou desku.
use crate::config::{Board, Config};
use crate::github::{git_sha_file, Blob, Hub, Tree};
use crate::mra::{fat_name, Mra};
use crate::{tr, Progress};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Obsah, který se má dostat na kartu.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Remote(Blob),
    Local { path: PathBuf, sha: String, size: u64 },
}

impl Content {
    pub fn sha(&self) -> &str {
        match self { Content::Remote(b) => &b.sha, Content::Local { sha, .. } => sha }
    }
    pub fn size(&self) -> u64 {
        match self { Content::Remote(b) => b.size, Content::Local { size, .. } => *size }
    }
}

#[derive(Clone, Debug)]
pub struct Support {
    pub name: String,
    pub blob: Blob,
}

#[derive(Clone, Debug)]
pub struct Core {
    pub id: String,
    pub group: String,
    /// Název složky v repozitáři, podle něj se hledají potřebné soubory.
    pub folder: String,
    /// Název bez desky a data, malými písmeny.
    pub stem: String,
    pub title: String,
    /// Název souboru pro novou instalaci.
    pub file: String,
    pub dest: String,
    pub rbf: Content,
    pub date: Option<u32>,
    pub support: Vec<Support>,
    /// Vedlejší varianta jádra, která se sama nenabízí k instalaci.
    pub variant: bool,
    pub arcade: bool,
    /// Složka v repozitáři s návodem, u arkád prázdná.
    pub url: String,
}

#[derive(Clone)]
pub struct Known {
    pub core: Option<usize>,
    pub date: Option<u32>,
    pub other_board: bool,
}

#[derive(Clone)]
pub struct Firmware {
    pub blob: Blob,
    pub version: u32,
    pub step: Option<(u32, Blob)>,
}

#[derive(Clone)]
pub struct Game {
    pub file: String,
    pub mra: Mra,
    pub core: usize,
    pub alternative: bool,
    /// Popis patří k počítači nebo konzoli, ne k arkádě.
    pub system: bool,
}

#[derive(Clone)]
pub struct Catalog {
    pub board: Board,
    pub cores: Vec<Core>,
    pub menu: Option<(String, Blob)>,
    pub firmware: Option<Firmware>,
    pub games: Vec<Game>,
    pub known: HashMap<String, Known>,
    /// Otisky známých verzí firmwaru.
    pub known_firmware: HashMap<String, u32>,
    pub notes: Vec<crate::Both>,
    /// Drobnosti, se kterými uživatel nemusí nic dělat.
    pub info: Vec<crate::Both>,
    /// False, když některý zdroj jader nešel načíst.
    pub complete: bool,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Tag { SiDi, SiDi128, Other }

/// Rozloží název jádra na základ, desku a datum.
fn split_name(file: &str) -> (Vec<String>, Option<Tag>, Option<u32>) {
    let base = file.rsplit_once('.').map_or(file, |x| x.0);
    let (mut keep, mut tag, mut date) = (Vec::new(), None, None);
    for tok in base.split(['_', '-', ' ']).filter(|t| !t.is_empty()) {
        let low = tok.to_lowercase();
        let digits = low.bytes().take_while(u8::is_ascii_digit).count();
        let set = |t: Tag, tag: &mut Option<Tag>| *tag = Some(t);
        match low.as_str() {
            "sidi128" => set(Tag::SiDi128, &mut tag),
            "sidi" | "sidi64" => set(Tag::SiDi, &mut tag),
            "mistica" | "mist" | "mister" => set(Tag::Other, &mut tag),
            _ if (digits == 6 || digits == 8) && low.len() >= digits => {
                let n: u32 = low[digits - 6..digits].parse().unwrap_or(0);
                if (1..=12).contains(&(n / 100 % 100)) && (1..=31).contains(&(n % 100)) {
                    date = Some(n);
                    if low.len() > digits + 1 {
                        keep.push(tok[digits..].to_string());
                    }
                } else {
                    keep.push(tok.to_string());
                }
            }
            _ if low.ends_with("mistica") => {
                set(Tag::Other, &mut tag);
                keep.push(tok[..tok.len() - 7].to_string());
            }
            _ => keep.push(tok.to_string()),
        }
    }
    (keep, tag, date)
}

/// Klíč pro porovnávání názvů: bez desky, data a velikosti písmen.
pub fn stem_of(file: &str) -> String {
    split_name(file).0.join("_").to_lowercase()
}

fn wanted(tag: Option<Tag>, board: Board, default: bool) -> bool {
    match tag {
        Some(Tag::SiDi) => board == Board::SiDi,
        Some(Tag::SiDi128) => board == Board::SiDi128,
        Some(Tag::Other) => false,
        None => default,
    }
}

struct Candidate {
    content: Content,
    words: Vec<String>,
    date: Option<u32>,
}

/// Nejnovější soubor od každé varianty.
fn newest(files: Vec<(String, Content)>, board: Board, default: bool) -> BTreeMap<String, Candidate> {
    let mut best: BTreeMap<String, Candidate> = BTreeMap::new();
    for (name, content) in files {
        let (words, tag, date) = split_name(&name);
        if !wanted(tag, board, default) {
            continue;
        }
        let stem = words.join("_").to_lowercase();
        if best.get(&stem).map_or(true, |b| date.unwrap_or(0) > b.date.unwrap_or(0)) {
            best.insert(stem, Candidate { content, words, date });
        }
    }
    best
}

fn in_dir<'a>(t: &'a Tree, dir: &str) -> impl Iterator<Item = (&'a str, &'a Blob)> + 'a {
    let pre = format!("{}/", dir.trim_matches('/'));
    t.files.iter().filter_map(move |b| b.path.strip_prefix(pre.as_str()).map(|r| (r, b)))
}

pub fn build(cfg: &Config, hub: &Hub, board: Board, p: &Progress) -> Result<Catalog> {
    let mut trees: HashMap<&str, Tree> = HashMap::new();
    let mut c = Catalog {
        board, cores: vec![], menu: None, firmware: None, games: vec![],
        known: HashMap::new(), known_firmware: HashMap::new(), notes: vec![], info: vec![], complete: true,
    };
    // Důvod a zdroje, u kterých se použil dřív uložený seznam.
    let mut offline: Vec<(String, Vec<&str>)> = Vec::new();
    for s in &cfg.sources {
        p.check()?;
        p.say(tr!("Zjišťuju novinky v {}", "Checking {}", s.repo), -1.0);
        match hub.tree(&s.repo, s.branch.as_deref()) {
            Ok(t) => {
                if let Some(e) = &t.offline {
                    match offline.iter_mut().find(|o| o.0 == *e) {
                        Some(o) => o.1.push(&s.repo),
                        None => offline.push((e.clone(), vec![&s.repo])),
                    }
                }
                trees.insert(&s.id, t);
            }
            Err(e) => {
                c.complete = false;
                c.notes.push(format!("{}: {e:#}", s.repo).into());
            }
        }
    }
    for (why, repos) in &offline {
        c.notes.push(crate::both!("Novinky teď nejde ověřit, používám seznam z posledního načtení. {why}. Týká se: {}", "Cannot check for news now, using the list from the last reading. {why}. Affects: {}", repos.join(", ")));
    }
    if trees.is_empty() {
        bail!("{}", tr!("Nepodařilo se načíst žádný zdroj. {}", "No source could be loaded. {}", crate::join(&c.notes)));
    }

    let mut mras: Vec<(Blob, String, bool, Option<usize>)> = Vec::new(); // popis, rozsah jader, alternativa, jádro systému
    for r in &cfg.systems {
        let Some(t) = trees.get(r.source.as_str()) else { continue };
        let mut folders: BTreeMap<&str, Vec<(&str, &Blob)>> = BTreeMap::new();
        for (rel, b) in in_dir(t, &r.path) {
            if let Some((f, rest)) = rel.split_once('/') {
                folders.entry(f).or_default().push((rest, b));
            }
        }
        for (folder, files) in folders {
            let live = |rest: &str| !rest.split('/').rev().skip(1).any(|d| cfg.skips_dir(d));
            let rbfs = files.iter().filter(|(r, b)| live(r) && b.ext() == "rbf")
                .map(|(_, b)| (b.file_name().to_string(), Content::Remote((*b).clone()))).collect();
            let best = newest(rbfs, board, false);
            if best.is_empty() {
                continue;
            }
            let main = best.keys().min_by_key(|k| (k.len(), k.to_string())).unwrap().clone();
            let title = cfg.names.get(folder).cloned().unwrap_or_else(|| folder.replace('_', " "));
            let support: Vec<Support> = files.iter()
                .filter(|(r, b)| !r.contains('/') && cfg.support_ext.contains(&b.ext()))
                .map(|(_, b)| Support { name: b.file_name().to_string(), blob: (*b).clone() }).collect();
            let repo = cfg.sources.iter().find(|s| s.id == r.source).map_or("", |s| s.repo.as_str());
            let url = format!("https://github.com/{repo}/tree/HEAD/{}/{folder}", r.path).replace(' ', "%20");
            let start = c.cores.len();
            let mut main_index = start;
            for (stem, cand) in best {
                let variant = stem != main;
                let title = if variant {
                    let extra = stem.strip_prefix(&main).map(|s| s.trim_matches('_').to_string()).filter(|s| !s.is_empty());
                    format!("{title} ({})", extra.unwrap_or_else(|| cand.words.join(" ")))
                } else {
                    main_index = c.cores.len();
                    title.clone()
                };
                c.cores.push(Core {
                    id: format!("{}/{folder}/{stem}", r.path), group: r.group.clone(), folder: folder.to_string(), stem,
                    file: format!("{}.rbf", fat_name(&title)), title, dest: r.dest.clone(), rbf: cand.content, date: cand.date,
                    support: support.clone(), variant, arcade: false, url: url.clone(),
                });
            }
            for (rest, b) in &files {
                match b.ext().as_str() {
                    "rbf" => {
                        let (w, tag, date) = split_name(b.file_name());
                        let ours = wanted(tag, board, false);
                        let stem = w.join("_").to_lowercase();
                        let core = (start..c.cores.len()).find(|i| c.cores[*i].stem == stem).unwrap_or(main_index);
                        c.known.entry(b.sha.clone()).or_insert(Known { core: ours.then_some(core), date, other_board: !ours });
                    }
                    "mra" if live(rest) => mras.push(((*b).clone(), String::new(), false, Some(main_index))),
                    e if cfg.support_ext.iter().any(|x| x == e) => {
                        c.known.entry(b.sha.clone()).or_insert(Known { core: None, date: None, other_board: false });
                    }
                    _ => {}
                }
            }
        }
    }

    for r in cfg.menu.iter().filter(|r| r.board == board) {
        let Some(t) = trees.get(r.source.as_str()) else { continue };
        match t.files.iter().find(|b| b.path == r.path) {
            Some(b) => c.menu = Some((r.file.clone(), b.clone())),
            None => c.notes.push(crate::both!("V repozitáři chybí menu {}.", "The menu {} is missing in the repository.", r.path)),
        }
    }

    for r in cfg.firmware.iter().filter(|r| r.board == board) {
        let Some(t) = trees.get(r.source.as_str()) else { continue };
        let mut best: Option<(u32, Blob)> = None;
        let mut step = None;
        for (rel, b) in in_dir(t, &r.path).filter(|(_, b)| b.ext() == "upg") {
            let (words, _, date) = split_name(b.file_name());
            let Some(d) = date else { continue };
            c.known_firmware.insert(b.sha.clone(), d);
            if rel.contains('/') || !words.first().is_some_and(|w| w.eq_ignore_ascii_case("firmware")) {
                continue;
            }
            if r.step == Some(d) {
                step = Some((d, b.clone()));
            } else if words.len() == 1 && best.as_ref().map_or(true, |x| d > x.0) {
                best = Some((d, b.clone()));
            }
        }
        c.firmware = best.map(|(version, blob)| Firmware { blob, version, step });
    }

    for r in cfg.arcade.iter().filter(|r| r.board == board) {
        let Some(t) = trees.get(r.source.as_str()) else { continue };
        let mut files = Vec::new();
        for (rel, b) in in_dir(t, &r.rbf) {
            if b.ext() == "rbf" && !rel.split('/').rev().skip(1).any(|d| cfg.skips_dir(d)) {
                files.push((b.file_name().to_string(), Content::Remote(b.clone())));
            }
        }
        for (stem, cand) in newest(files, board, true) {
            let name = cand.words.join("_");
            if c.cores.iter().any(|x| x.arcade && x.stem == stem) {
                continue; // stejné jádro už nabízí dřívější zdroj
            }
            c.known.insert(cand.content.sha().to_string(), Known { core: Some(c.cores.len()), date: cand.date, other_board: false });
            c.cores.push(Core {
                id: format!("{}/{stem}", r.rbf), group: r.group.clone(), folder: name.clone(), stem, title: name.clone(),
                file: format!("{name}.rbf"), dest: r.dest.clone(), rbf: cand.content, date: cand.date, support: vec![], variant: false, arcade: true, url: String::new(),
            });
        }
        if r.archives {
            for (_, b) in in_dir(t, &r.rbf).filter(|(_, b)| b.ext() == "rar") {
                if let Err(e) = add_archive(&mut c, hub, b, r, p) {
                    p.check()?;
                    c.complete = false;
                    c.notes.push(format!("{}: {e:#}", b.file_name()).into());
                }
            }
        }
        for (dir, alt) in [(&r.mra, false), (&r.mra_alt, true)] {
            if dir.is_empty() {
                continue;
            }
            for (rel, b) in in_dir(t, dir).filter(|(_, b)| b.ext() == "mra") {
                if alt || !rel.contains('/') {
                    mras.push((b.clone(), r.rbf.clone(), alt, None));
                }
            }
        }
    }

    let blobs: Vec<Blob> = mras.iter().map(|m| m.0.clone()).collect();
    let got = hub.fetch_all(&blobs, &tr!("Popisy arkádových her", "Arcade game descriptions"), p);
    p.check()?;
    let by_stem: HashMap<String, usize> = c.cores.iter().enumerate().filter(|(_, x)| x.arcade && !x.id.contains('#')).map(|(i, x)| (x.stem.clone(), i)).collect();
    let (mut bad, mut failed) = (Vec::new(), 0);
    for ((b, _, alternative, sys), path) in mras.into_iter().zip(got) {
        let Ok(bytes) = path.and_then(|p| Ok(std::fs::read(p)?)) else { failed += 1; continue };
        let Ok(mut mra) = Mra::parse(&bytes) else { bad.push(b.file_name().to_string()); continue };
        mra.complete(&cfg.rom_parts);
        let core = match sys {
            Some(i) => Some(i),
            None => mra.core().and_then(|r| by_stem.get(&r.replace(['-', ' '], "_")).copied()),
        };
        let file = b.file_name().trim_end_matches(".mra").trim_end_matches(".MRA").to_string();
        if let Some(core) = core {
            c.games.push(Game { file, mra, core, alternative, system: sys.is_some() });
        }
    }
    if failed > 0 {
        c.notes.push(crate::both!("Nestažené popisy arkádových her: {failed}. Zkus kartu načíst znovu.", "Arcade game descriptions not downloaded: {failed}. Try reading the card again."));
    }
    if !bad.is_empty() {
        c.info.push(crate::both!("Popis arkádové hry je v repozitáři poškozený, přeskakuju: {}", "Broken arcade game description in the repository, skipped: {}", bad.join(", ")));
    }
    let mut seen = std::collections::HashSet::new();
    let cores = &c.cores;
    c.games.retain(|g| seen.insert((g.alternative, cores[g.core].stem.clone(), g.mra.arc_file(&g.file).to_lowercase())));
    c.games.sort_by_key(|g| g.mra.title(&g.file).to_lowercase());
    if c.cores.is_empty() {
        bail!("{}", tr!("V repozitářích se nenašla žádná jádra pro {}. {}", "No cores for {} were found in the repositories. {}", board.name(), crate::join(&c.notes)));
    }
    Ok(c)
}

/// Starší arkády pro SiDi jsou jen v archivech RAR. Rozbalí je `tar`, který je součástí Windows 11.
fn add_archive(c: &mut Catalog, hub: &Hub, b: &Blob, r: &crate::config::ArcadeRule, p: &Progress) -> Result<()> {
    let dir = hub.unpack_dir(&b.sha);
    let done = dir.join("done");
    let files = dir.join("files");
    if !done.exists() {
        p.say(tr!("Rozbaluju {}", "Unpacking {}", b.file_name()), -1.0);
        let rar = hub.fetch(b, &|_| {}, p)?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&files)?;
        let mut cmd = crate::win::tar()?;
        cmd.arg("-xf").arg(&rar).arg("-C").arg(&files);
        let out = cmd.output().with_context(|| tr!("nejde spustit tar z Windows", "cannot run tar from Windows"))?;
        if !out.status.success() {
            bail!("{}", tr!("archiv RAR nejde rozbalit, je potřeba aktuální Windows 11 ({})", "cannot unpack the RAR archive, an up-to-date Windows 11 is required ({})", String::from_utf8_lossy(&out.stderr).trim()));
        }
        std::fs::write(&done, "")?;
    }
    let mut list = Vec::new();
    walk(&files, &mut list, 0)?;
    let rbfs = list.iter().filter_map(|f| {
        let name = f.file_name()?.to_str()?.to_string();
        (crate::github::ext_of(&name) == "rbf").then_some((name, f))
    });
    let mut found = Vec::new();
    for (name, f) in rbfs {
        found.push((name, Content::Local { path: f.clone(), sha: git_sha_file(f)?, size: f.metadata()?.len() }));
    }
    for (stem, cand) in newest(found, c.board, true) {
        if c.cores.iter().any(|x| x.arcade && x.stem == stem) {
            continue;
        }
        let name = cand.words.join("_");
        c.known.insert(cand.content.sha().to_string(), Known { core: Some(c.cores.len()), date: cand.date, other_board: false });
        // Křížek v id označuje jádro z archivu: popisy MRA jsou pro novější jádra a k těmhle nepatří.
        c.cores.push(Core {
            id: format!("{}#{stem}", b.path), group: format!("{}-old", r.group), folder: name.clone(), stem, title: name.clone(),
            file: format!("{name}.rbf"), dest: r.dest.clone(), rbf: cand.content, date: cand.date, support: vec![], variant: true, arcade: true, url: String::new(),
        });
    }
    Ok(())
}

fn walk(d: &Path, out: &mut Vec<PathBuf>, depth: usize) -> Result<()> {
    for e in std::fs::read_dir(d)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() && depth < 6 {
            walk(&e.path(), out, depth + 1)?;
        } else if t.is_file() {
            out.push(e.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(f: &str) -> (String, Option<Tag>, Option<u32>) {
        let (w, t, d) = split_name(f);
        (w.join("_").to_lowercase(), t, d)
    }
    #[test]
    fn names() {
        assert_eq!(s("C64_SiDi128_250906.rbf"), ("c64".into(), Some(Tag::SiDi128), Some(250906)));
        assert_eq!(s("jtkiwi_SiDi_20231026.rbf"), ("jtkiwi".into(), Some(Tag::SiDi), Some(231026)));
        assert_eq!(s("Coleco_rampa_SiDi_220525.rbf"), ("coleco_rampa".into(), Some(Tag::SiDi), Some(220525)));
        assert_eq!(s("MiSTery_mistica_210711.rbf"), ("mistery".into(), Some(Tag::Other), Some(210711)));
        assert_eq!(s("MiSTery_SiDi128_250321.rbf").0, "mistery");
        assert_eq!(s("pcw-sidi128.rbf"), ("pcw".into(), Some(Tag::SiDi128), None));
        assert_eq!(s("coco_SiDi_20200518a.rbf"), ("coco".into(), Some(Tag::SiDi), Some(200518)));
        assert_eq!(s("SMS-Nuked_SiDi128_250731.rbf").0, "sms_nuked");
        assert_eq!(s("1942.rbf"), ("1942".into(), None, None));
    }
}
