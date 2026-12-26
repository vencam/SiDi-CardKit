//! Hry pro počítače a konzole ze složky v počítači: rozpoznání systému, i uvnitř archivů, a umístění na kartu.
use crate::archive;
use crate::config::{Config, GameSystem};
use crate::github::ext_of;
use crate::mra::{list_zip, open_zip, Place, ZipEntry};
use crate::{tr, Progress};
use anyhow::{bail, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Kde soubor leží.
#[derive(Clone, Debug)]
pub enum From {
    File(PathBuf),
    Zip(ZipEntry),
    /// Soubor v archivu 7z nebo rar, `name` je přesně to, co vypsal tar.
    Packed { archive: Arc<PathBuf>, name: String },
}

#[derive(Clone, Debug)]
pub struct Copy {
    pub from: From,
    pub rel: String,
    pub size: u64,
}

/// Jedna hra. U her na CD k ní patří i všechny stopy.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    /// Pořadí v `Config::game_systems`.
    pub sys: Option<usize>,
    /// Podsložka pod složkou systému.
    pub sub: String,
    pub files: Vec<Copy>,
    pub group: Option<usize>,
    pub on: bool,
    /// Na kartě už je.
    pub present: bool,
}

impl Item {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Soubory, u kterých systém nejde poznat a musí ho určit uživatel.
#[derive(Clone, Debug)]
pub struct Group {
    pub place: String,
    pub ext: String,
    pub count: usize,
    pub options: Vec<usize>,
    pub pick: Option<usize>,
}

#[derive(Clone, Default)]
pub struct Import {
    pub items: Vec<Item>,
    pub groups: Vec<Group>,
    pub unknown: BTreeMap<String, usize>,
    pub problems: Vec<String>,
    /// Archivy se hrami pro arkády, ty mají vlastní stránku.
    pub arcade: usize,
    /// Složka na kartě a názvy souborů, které v ní už jsou.
    dirs: HashMap<usize, (String, HashSet<String>)>,
}

/// Soubor nalezený ve složce nebo v archivu.
struct Raw {
    from: From,
    /// Složky od vybrané až k souboru.
    dirs: Arc<Vec<String>>,
    /// Archiv, ve kterém soubor je.
    pack: Option<Arc<String>>,
    name: String,
    size: u64,
}

const DISC: [&str; 5] = ["bin", "img", "iso", "wav", "sub"];

pub fn import(cfg: &Config, from: &Path, root: &Path, wanted: &HashSet<String>, store: &Path, p: &Progress) -> Result<Import> {
    if root.parent().is_none() && from.starts_with(root) {
        bail!("{}", tr!("Vyber složku v počítači, ne na kartě.", "Choose a folder on this computer, not on the card."));
    }
    let mut im = Import::default();
    let raw = gather(cfg, from, wanted, store, &mut im, p)?;
    sort(cfg, raw, &mut im);
    let used: HashSet<usize> = im.items.iter().filter_map(|x| x.sys).collect();
    for s in used { im.learn(cfg, s, root, p)?; }
    im.items.sort_by_cached_key(|x| x.name.to_lowercase());
    Ok(im)
}

impl Import {
    /// Přiřadí skupině systém, None ji zase vynechá.
    pub fn choose(&mut self, cfg: &Config, group: usize, sys: Option<usize>, root: &Path, p: &Progress) -> Result<()> {
        self.groups[group].pick = sys;
        for x in self.items.iter_mut().filter(|x| x.group == Some(group)) {
            (x.sys, x.on, x.present) = (sys, sys.is_some(), false);
        }
        if let Some(s) = sys { self.learn(cfg, s, root, p)?; }
        Ok(())
    }

    /// Zjistí, kam na kartě hry systému patří a které tam už jsou.
    fn learn(&mut self, cfg: &Config, s: usize, root: &Path, p: &Progress) -> Result<()> {
        if !self.dirs.contains_key(&s) {
            let sys = &cfg.game_systems[s];
            p.say(tr!("Čtu na kartě složku {}", "Reading the {} folder on the card", sys.dir), -1.0);
            let all: Vec<&String> = std::iter::once(&sys.dir).chain(&sys.dirs).collect();
            // Přednost má složka, kterou uživatel na kartě opravdu používá.
            let used = all.iter().find(|d| std::fs::read_dir(root.join(d)).is_ok_and(|mut r| r.next().is_some())).copied().unwrap_or(&sys.dir).clone();
            let mut names = HashSet::new();
            let mut todo: Vec<PathBuf> = all.iter().map(|d| root.join(d)).collect();
            while let Some(d) = todo.pop() {
                p.check()?;
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    match e.file_type() {
                        Ok(t) if t.is_dir() => todo.push(e.path()),
                        Ok(_) => { names.insert(e.file_name().to_string_lossy().to_lowercase()); }
                        _ => {}
                    }
                }
            }
            self.dirs.insert(s, (used, names));
        }
        let names = &self.dirs[&s].1;
        for x in self.items.iter_mut().filter(|x| x.sys == Some(s)) {
            x.present = names.contains(&safe(&x.files[0].rel).to_lowercase());
            x.on &= !x.present;
        }
        Ok(())
    }

    pub fn dir(&self, s: usize) -> &str {
        self.dirs.get(&s).map_or("", |d| d.0.as_str())
    }

    /// Kolik her je vybraných.
    pub fn selected(&self) -> usize {
        self.items.iter().filter(|x| x.on && x.sys.is_some() && !x.present).count()
    }

    /// Vybrané hry i s cílem na kartě. Dvě hry se stejným cílem se nepřepíšou, platí první.
    pub fn copies(&self) -> Vec<Copy> {
        let mut taken = HashSet::new();
        let mut v = Vec::new();
        for x in self.items.iter().filter(|x| x.on && !x.present) {
            let Some(s) = x.sys else { continue };
            let base = if x.sub.is_empty() { self.dir(s).to_string() } else { format!("{}/{}", self.dir(s), x.sub) };
            for f in &x.files {
                let rel = format!("{base}/{}", safe(&f.rel));
                if taken.insert(rel.to_lowercase()) { v.push(Copy { from: f.from.clone(), rel, size: f.size }); }
            }
        }
        v
    }
}

/// Projde složku i archivy v ní.
fn gather(cfg: &Config, from: &Path, wanted: &HashSet<String>, store: &Path, im: &mut Import, p: &Progress) -> Result<Vec<Raw>> {
    let mut out = Vec::new();
    let top = from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut todo = vec![(from.to_path_buf(), vec![top], 0)];
    let mut first = true;
    let say = || p.say(tr!("Hledám hry v {}", "Looking for games in {}", from.display()), -1.0);
    say();
    while let Some((d, dirs, depth)) = todo.pop() {
        p.check()?;
        let rd = match std::fs::read_dir(&d) { Ok(x) => x, Err(e) if first => return Err(e.into()), Err(_) => continue };
        first = false;
        let mut files = Vec::new();
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if t.is_dir() && depth < 8 {
                let mut v = dirs.clone();
                v.push(name);
                todo.push((e.path(), v, depth + 1));
            } else if t.is_file() {
                files.push((name, e.path(), e.metadata().map_or(0, |m| m.len())));
            }
        }
        files.sort();
        let dirs = Arc::new(dirs);
        for (name, path, size) in files {
            p.check()?;
            let zip = ext_of(&name) == "zip";
            if !zip && !archive::is_archive(&name) {
                out.push(Raw { from: From::File(path), dirs: dirs.clone(), pack: None, name, size });
                continue;
            }
            p.say(tr!("Čtu archiv {name}", "Reading archive {name}"), -1.0);
            let got = if zip { in_zip(cfg, &path, &name, &dirs, wanted) } else { in_archive(&path, &name, &dirs, store, p) };
            match got {
                Ok(v) if for_arcade(cfg, &name, &v, wanted) => im.arcade += 1,
                Ok(v) => out.extend(v),
                Err(e) => { p.check()?; im.problems.push(format!("{name}: {e:#}")) }
            }
            say();
        }
    }
    crate::mra::close_packs();
    out.retain(|r| !junk(cfg, r));
    Ok(out)
}

/// Skryté soubory z Macu a BIOSy, které mají vlastní místo na kartě, nejsou hry.
fn junk(cfg: &Config, r: &Raw) -> bool {
    r.name.starts_with("._") || r.dirs.iter().any(|d| d == "__MACOSX") || cfg.required.iter().any(|q| q.alias.iter().chain([&q.file]).any(|n| n.eq_ignore_ascii_case(&r.name)))
}

/// Zip arkádové hry poznáme podle názvu, když v něm není nic, co by patřilo jinam.
fn for_arcade(cfg: &Config, name: &str, v: &[Raw], wanted: &HashSet<String>) -> bool {
    let zip = format!("{}.zip", stem(name)).to_lowercase();
    wanted.contains(&zip) && !v.iter().any(|r| { let e = ext_of(&r.name); by_folder(cfg, &r.dirs, None, &e).is_some() || by_ext(cfg, &e).is_some() && real(&e, r.size) })
}

fn split(dirs: &[String], path: &str) -> (Arc<Vec<String>>, String) {
    let path = path.replace('\\', "/");
    let mut v: Vec<&str> = path.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..").collect();
    let name = v.pop().unwrap_or("").to_string();
    (Arc::new(dirs.iter().cloned().chain(v.into_iter().map(String::from)).collect()), name)
}

fn in_zip(cfg: &Config, path: &Path, name: &str, dirs: &[String], wanted: &HashSet<String>) -> Result<Vec<Raw>> {
    let mut out = Vec::new();
    let mut add = |list: Vec<ZipEntry>, dirs: &[String], pack: &str| {
        let pack = Arc::new(stem(pack).to_string());
        let mut inner = Vec::new();
        for e in list {
            let (d, n) = split(dirs, &e.name);
            if ext_of(&n) == "zip" { inner.push((e.index, d, n)); continue }
            out.push(Raw { size: e.size, from: From::Zip(e), dirs: d, pack: Some(pack.clone()), name: n });
        }
        inner
    };
    for (i, d, n) in add(list_zip(path)?, dirs, name) {
        // Balík zipů pro arkády se neotevírá, bývají jich tisíce.
        if wanted.contains(&n.to_lowercase()) && !d.iter().any(|x| cfg.game_systems.iter().any(|s| word(s, x) > 0)) { continue }
        let d: Vec<String> = d.iter().cloned().chain([stem(name).to_string()]).collect();
        if let Ok(v) = list_zip(Place { path: path.to_path_buf(), inner: Some(i) }) { add(v, &d, &n); }
    }
    Ok(out)
}

fn in_archive(path: &Path, name: &str, dirs: &[String], store: &Path, p: &Progress) -> Result<Vec<Raw>> {
    let (file, pack) = (Arc::new(path.to_path_buf()), Arc::new(stem(name).to_string()));
    Ok(archive::list(path, store, p)?.into_iter().map(|(line, size)| {
        let (dirs, name) = split(dirs, &line);
        Raw { from: From::Packed { archive: file.clone(), name: line }, dirs, pack: Some(pack.clone()), name, size }
    }).collect())
}

/// Rozdělí soubory na hry a určí jejich systém.
fn sort(cfg: &Config, raw: Vec<Raw>, im: &mut Import) {
    // Soubory ze stejné složky stejného archivu, kvůli hrám na CD.
    let mut near: HashMap<(Arc<Vec<String>>, Option<Arc<String>>), Vec<usize>> = HashMap::new();
    for (i, r) in raw.iter().enumerate() { near.entry((r.dirs.clone(), r.pack.clone())).or_default().push(i); }
    let mut tracks: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut part: HashSet<usize> = HashSet::new();
    for (i, r) in raw.iter().enumerate().filter(|x| ext_of(&x.1.name) == "cue") {
        let here = &near[&(r.dirs.clone(), r.pack.clone())];
        let cues = here.iter().filter(|k| ext_of(&raw[**k].name) == "cue").count();
        let found: Result<Vec<usize>, String> = match sheet(r) {
            Some(names) => names.iter().map(|n| here.iter().copied().find(|k| raw[*k].name.eq_ignore_ascii_case(n)).ok_or(n.clone())).collect(),
            // V 7z a rar se obsah neotevírá, stopy se poznají podle názvu.
            None => Ok(here.iter().copied().filter(|k| DISC.contains(&ext_of(&raw[*k].name).as_str()) && (cues == 1 || raw[*k].name.to_lowercase().starts_with(&stem(&r.name).to_lowercase()))).collect()),
        };
        match found {
            Ok(v) if !v.is_empty() => { part.extend(&v); tracks.insert(i, v); }
            Ok(_) => { im.problems.push(tr!("{}: chybí k němu obraz disku", "{}: its disc image is missing", r.name)); part.insert(i); }
            Err(n) => { im.problems.push(tr!("{}: chybí k němu {n}", "{}: {n} is missing", r.name)); part.insert(i); }
        }
    }
    for (i, r) in raw.iter().enumerate() {
        if part.contains(&i) { continue }
        let ext = ext_of(&r.name);
        let mut sys = by_folder(cfg, &r.dirs, r.pack.as_deref(), &ext);
        if ext == "md" && !real(&ext, r.size) { sys = None; }
        let sure = sys.is_some();
        let sys = sys.or_else(|| by_ext(cfg, &ext).filter(|_| real(&ext, r.size)).map(|s| (s, r.dirs.len())));
        let options: Vec<usize> = if sys.is_some() || !real(&ext, r.size) { vec![] } else { (0..cfg.game_systems.len()).filter(|s| cfg.game_systems[*s].maybe.contains(&ext)).collect() };
        if sys.is_none() && options.is_empty() {
            if r.pack.is_none() { *im.unknown.entry(ext).or_default() += 1; }
            continue;
        }
        let mut sub: Vec<String> = match sys { Some((_, at)) if sure => r.dirs[at.min(r.dirs.len())..].iter().map(|d| safe(d)).collect(), _ => vec![] };
        let mut files = vec![i];
        if let Some(v) = tracks.get(&i) {
            // Hra na CD má víc souborů, proto dostane vlastní složku. Když ji už má, nechá si ji.
            let alone = near[&(r.dirs.clone(), r.pack.clone())].iter().filter(|k| ext_of(&raw[**k].name) == "cue").count() == 1;
            if !alone || sub.is_empty() { sub.push(safe(stem(&r.name))); }
            files.extend(v);
        }
        let group = (!options.is_empty()).then(|| {
            let place = r.dirs.get(1).unwrap_or(&r.dirs[0]).clone();
            let k = im.groups.iter().position(|g| g.place == place && g.ext == ext).unwrap_or_else(|| {
                im.groups.push(Group { place, ext: ext.clone(), count: 0, options, pick: None });
                im.groups.len() - 1
            });
            im.groups[k].count += 1;
            k
        });
        let files = files.into_iter().map(|k| Copy { from: raw[k].from.clone(), rel: raw[k].name.clone(), size: raw[k].size }).collect();
        im.items.push(Item { name: r.name.clone(), sys: sys.map(|s| s.0), sub: sub.join("/"), files, group, on: sys.is_some(), present: false });
    }
}

/// Názvy stop ze souboru CUE.
fn sheet(r: &Raw) -> Option<Vec<String>> {
    if matches!(r.from, From::Packed { .. }) || r.size > 1 << 20 { return None }
    let mut b = Vec::new();
    match &r.from {
        From::File(f) => { std::fs::File::open(f).ok()?.take(1 << 20).read_to_end(&mut b).ok()?; }
        From::Zip(e) => { open_zip(&e.zip).ok()?.by_index(e.index).ok()?.take(1 << 20).read_to_end(&mut b).ok()?; }
        From::Packed { .. } => return None,
    }
    Some(track_names(b))
}

/// Soubory se stopami, které uvádí CUE na disku.
pub(crate) fn tracks(cue: &Path) -> Option<Vec<String>> {
    let mut b = Vec::new();
    std::fs::File::open(cue).ok()?.take(1 << 20).read_to_end(&mut b).ok()?;
    Some(track_names(b))
}

fn track_names(b: Vec<u8>) -> Vec<String> {
    let text = String::from_utf8(b).unwrap_or_else(|e| crate::win::from_ansi(e.as_bytes()));
    let mut v: Vec<String> = Vec::new();
    for l in text.lines().map(|l| l.trim().trim_start_matches('\u{feff}')) {
        let Some(x) = l.get(..5).filter(|s| s.eq_ignore_ascii_case("file ")).map(|_| l[5..].trim()) else { continue };
        let n = match x.strip_prefix('"') { Some(q) => q.split('"').next().unwrap_or(""), None => x.rsplit_once(' ').map_or(x, |p| p.0) };
        let n = n.rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if !v.contains(&n) { v.push(n); }
    }
    v
}

fn stem(n: &str) -> &str {
    n.rsplit_once('.').map_or(n, |x| x.0)
}

/// Jen slova z písmen a číslic: „Sega - Mega Drive“ → „ sega mega drive “.
fn plain(s: &str) -> String {
    let t: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    format!(" {} ", t.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Jak dlouhý název systému je v názvu složky. Hodně krátké názvy (GB, MD) musí být celá složka.
fn word(s: &GameSystem, dir: &str) -> usize {
    let d = plain(dir);
    let own = std::iter::once(&s.dir).chain(&s.dirs).chain(&s.words);
    own.map(|w| plain(w)).filter(|w| if w.len() <= 4 { d == *w } else { d.contains(w.as_str()) }).map(|w| w.len()).max().unwrap_or(0)
}

fn takes(s: &GameSystem, ext: &str) -> bool {
    s.ext.iter().chain(&s.maybe).any(|e| e == ext)
}

/// Systém podle složek a kolikátou složkou jeho hry začínají. Rozhoduje vnější složka, uvnitř už bývají názvy her.
fn by_folder(cfg: &Config, dirs: &[String], pack: Option<&String>, ext: &str) -> Option<(usize, usize)> {
    let best = |d: &str| (0..cfg.game_systems.len()).filter(|s| takes(&cfg.game_systems[*s], ext)).map(|s| (word(&cfg.game_systems[s], d), s)).filter(|x| x.0 > 0).max_by_key(|x| (x.0, usize::MAX - x.1)).map(|x| x.1);
    dirs.iter().enumerate().find_map(|(k, d)| Some((best(d)?, k + 1))).or_else(|| Some((best(pack?)?, dirs.len())))
}

fn by_ext(cfg: &Config, ext: &str) -> Option<usize> {
    cfg.game_systems.iter().position(|s| s.ext.iter().any(|e| e == ext))
}

/// Přípony, které používají i běžné soubory: návody .md, certifikáty .crt a podobně.
fn real(ext: &str, size: u64) -> bool {
    match ext {
        "md" => size >= 16384 && size % 512 == 0,
        "crt" | "int" | "vec" | "col" | "sg" | "gen" => size >= 4096,
        "st" | "neo" => size >= 100_000,
        _ => size > 0,
    }
}

/// Název, který na kartě projde.
fn safe(n: &str) -> String {
    let t: String = n.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let t = t.trim_end_matches([' ', '.']).trim_start();
    if t.is_empty() { "_".into() } else { t.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_system_by_folder() {
        let cfg = Config::default_config();
        let at = |dirs: &[&str], ext: &str| {
            let d: Vec<String> = dirs.iter().map(|s| s.to_string()).collect();
            by_folder(&cfg, &d, None, ext).map(|(s, k)| (cfg.game_systems[s].dir.as_str(), k))
        };
        assert_eq!(at(&["Hry", "Nintendo - Super Nintendo Entertainment System"], "bin"), Some(("SNES", 2)));
        assert_eq!(at(&["Hry", "Nintendo - Game Boy Advance", "A"], "bin"), Some(("GBA", 2)));
        assert_eq!(at(&["Hry", "Atari - 2600"], "bin"), Some(("MA2601", 2)));
        assert_eq!(at(&["MSX", "Star Trek Enterprise"], "dsk"), Some(("MSX", 1)));
        assert_eq!(at(&["Hry", "md soubory"], "bin"), None);
        assert_eq!(at(&["NES"], "sfc"), None);
    }

    #[test]
    fn sorts_and_keeps_what_is_on_card() {
        let cfg = Config::default_config();
        let top = std::env::temp_dir().join(format!("cardkit-import-{}", std::process::id()));
        let (from, card) = (top.join("hry"), top.join("karta"));
        let put = |f: &Path, d: &[u8]| { std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, d).unwrap(); };
        put(&from.join("a.nes"), b"1");
        put(&from.join("b.nes"), b"1");
        put(&from.join("README.md"), b"navod");
        put(&from.join("PSX/hra.cue"), b"FILE \"hra 1.bin\" BINARY\r\nFILE \"hra 2.bin\" BINARY\r\n");
        put(&from.join("PSX/hra 1.bin"), b"1");
        put(&from.join("PSX/hra 2.bin"), b"2");
        put(&from.join("neco/x.dsk"), b"1");
        put(&card.join("NES/B/B.NES"), b"1");
        put(&card.join("ATARI_ST/x.st"), b"1");
        let p = Progress::silent();
        let mut im = import(&cfg, &from, &card, &HashSet::new(), &top.join("tmp"), &p).unwrap();
        let rel = |im: &Import| { let mut v: Vec<String> = im.copies().into_iter().map(|c| c.rel).collect(); v.sort(); v };
        assert_eq!(rel(&im), ["NES/a.nes", "PSX/hra/hra 1.bin", "PSX/hra/hra 2.bin", "PSX/hra/hra.cue"]);
        assert_eq!((im.groups.len(), im.selected()), (1, 2));
        let msx = cfg.game_systems.iter().position(|s| s.dir == "MSX");
        im.choose(&cfg, 0, msx, &card, &p).unwrap();
        assert!(rel(&im).contains(&"MSX/x.dsk".to_string()));
        im.choose(&cfg, 0, None, &card, &p).unwrap();
        assert_eq!(im.selected(), 2);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
