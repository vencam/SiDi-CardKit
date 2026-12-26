//! Převod popisů arkád (MRA) na soubory ROM a ARC pro SiDi.
//! Chování kopíruje oficiální nástroj mist-devel/mra-tools-c, testy porovnávají výstup s jeho výsledky.
use crate::tr;
use anyhow::{bail, Context, Result};
use md5::{Digest, Md5};
use roxmltree::Node;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
pub struct Part {
    pub name: Option<String>,
    pub crcs: Vec<u32>,
    pub data: Option<Vec<u8>>,
    pub repeat: usize,
    pub offset: usize,
    pub length: usize,
    pub pattern: Option<Vec<u8>>,
    /// Součty kusů, ze kterých jde soubor spojit, když celý není.
    pub(crate) join: Vec<u32>,
    /// Zipy, ve kterých soubor bývá.
    pub usual: Vec<String>,
    map_index: usize,
}

#[derive(Clone, Debug)]
pub enum Piece {
    Part(Part),
    Group { width: usize, repeat: usize, interleaved: bool, parts: Vec<Part> },
}

#[derive(Clone, Debug, Default)]
pub struct Rom {
    pub index: i64,
    pub zips: Vec<String>,
    pub md5: Option<String>,
    pub pieces: Vec<Piece>,
    pub patches: Vec<(usize, Vec<u8>)>,
}

#[derive(Clone, Debug, Default)]
struct Dip {
    bits: String,
    name: String,
    ids: Option<String>,
    values: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Mra {
    pub name: Option<String>,
    pub setname: Option<String>,
    pub mameversion: Option<String>,
    pub year: Option<String>,
    pub manufacturer: Option<String>,
    pub category: Option<String>,
    pub rbf: Option<String>,
    pub rbf_alt: Option<String>,
    pub roms: Vec<Rom>,
    nvram: Option<i64>,
    defaults: u64,
    base: i64,
    page_id: i64,
    page_name: Option<String>,
    dips: Vec<Dip>,
    buttons: Option<String>,
}

fn text_of(n: Node) -> String {
    n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect()
}

fn opt_text(n: Node) -> Option<String> {
    let t = text_of(n).trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Číslo desítkově, nebo s předponou 0x šestnáctkově.
fn number(s: &str) -> i64 {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).unwrap_or(0);
    }
    let end = s.char_indices().find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-'))).map_or(s.len(), |x| x.0);
    s[..end].parse().unwrap_or(0)
}

fn usize_of(s: &str) -> usize {
    number(s).max(0) as usize
}

fn hex_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut hi: Option<u8> = None;
    for c in s.chars() {
        let v = c.to_digit(16).map(|v| v as u8);
        match (hi, v) {
            (None, v) => hi = v,
            (Some(h), Some(l)) => {
                out.push(h << 4 | l);
                hi = None;
            }
            (Some(h), None) => {
                out.push(h);
                hi = None;
            }
        }
    }
    out.extend(hi);
    out
}

fn data_text(n: Node) -> Option<Vec<u8>> {
    let t = text_of(n);
    (!t.trim().is_empty()).then(|| hex_bytes(t.trim_start()))
}

fn read_part(n: Node, index: usize) -> Part {
    let mut p = Part { map_index: index, ..Default::default() };
    for a in n.attributes() {
        let v = a.value();
        match a.name() {
            "crc" => p.crcs = v.split([',', '|']).filter_map(|c| u32::from_str_radix(c.trim(), 16).ok()).filter(|c| *c != 0).collect(),
            "name" => p.name = Some(v.to_string()),
            "repeat" => p.repeat = usize_of(v),
            "offset" => p.offset = usize_of(v),
            "length" | "size" => p.length = usize_of(v),
            "pattern" => p.pattern = Some(v.bytes().collect()),
            "map" => {
                let mut pat = Vec::new();
                for (i, c) in v.bytes().rev().enumerate() {
                    if c != b'0' {
                        if pat.is_empty() {
                            p.map_index = i;
                        }
                        pat.push(c - 1);
                    }
                }
                p.pattern = Some(pat);
            }
            _ => {}
        }
    }
    if p.name.is_none() {
        p.data = data_text(n);
    }
    p
}

fn read_rom(n: Node) -> Rom {
    let mut r = Rom { index: number(n.attribute("index").unwrap_or("0")), ..Default::default() };
    r.zips = n.attribute("zip").unwrap_or("").split('|').map(|z| z.trim().replace('\\', "/"))
        .filter_map(|z| z.rsplit('/').next().map(str::to_string)).filter(|z| !z.is_empty()).collect();
    r.md5 = n.attribute("md5").map(|m| m.trim().to_lowercase()).filter(|m| m != "none" && !m.is_empty());
    for c in n.children().filter(Node::is_element) {
        match c.tag_name().name() {
            "patch" => r.patches.push((usize_of(c.attribute("offset").unwrap_or("0")), data_text(c).unwrap_or_default())),
            "part" => r.pieces.push(Piece::Part(read_part(c, r.pieces.len()))),
            "group" | "interleave" => {
                let mut parts: Vec<Part> = Vec::new();
                for x in c.children().filter(|x| x.has_tag_name("part")) {
                    parts.push(read_part(x, parts.len()));
                }
                parts.sort_by_key(|p| p.map_index);
                r.pieces.push(Piece::Group {
                    width: usize_of(c.attribute("output").or(c.attribute("width")).unwrap_or("8")),
                    repeat: usize_of(c.attribute("repeat").unwrap_or("0")),
                    interleaved: c.attribute("interleaved").map_or(true, |v| number(v) != 0),
                    parts,
                });
            }
            _ => {}
        }
    }
    r
}

/// Opraví nejčastější prohřešky ručně psaných popisů: hodnoty bez uvozovek, chybějící mezery,
/// samotný znak & a neuzavřený kořenový prvek.
fn repair(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 64);
    let mut it = s.char_indices().peekable();
    let (mut tag, mut quote) = (false, None);
    while let Some((i, c)) = it.next() {
        match (quote, c) {
            (_, '&') => {
                let rest = &s[i + 1..];
                let entity = rest.find(';').is_some_and(|e| e > 0 && e < 8 && rest[..e].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#'));
                o.push_str(if entity { "&" } else { "&amp;" });
            }
            (Some(q), _) => {
                o.push(c);
                if c == q {
                    quote = None;
                    if it.peek().is_some_and(|x| x.1.is_ascii_alphabetic()) {
                        o.push(' ');
                    }
                }
            }
            (None, '"' | '\'') if tag => {
                quote = Some(c);
                o.push(c);
            }
            (None, '=') if tag => {
                o.push('=');
                if it.peek().is_some_and(|x| x.1.is_ascii_alphanumeric()) {
                    o.push('"');
                    while let Some((_, d)) = it.next_if(|x| x.1.is_ascii_alphanumeric()) {
                        o.push(d);
                    }
                    o.push('"');
                }
            }
            _ => {
                tag = (tag || c == '<') && c != '>';
                o.push(c);
            }
        }
    }
    let end = "</misterromdescription>";
    if !o.to_lowercase().trim_end().ends_with(end) {
        o.push_str(end);
    }
    o
}

fn strip_comments(mut s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    while let Some(i) = s.find("<!--") {
        o.push_str(&s[..i]);
        s = s[i + 4..].find("-->").map_or("", |e| &s[i + 4 + e + 3..]);
    }
    o + s
}

/// Odstraní znaky, které v názvu souboru na kartě být nesmějí.
pub fn fat_name(s: &str) -> String {
    let t: String = s.chars().map(|c| match c {
        ':' | '?' | '/' | '\\' | '*' | '"' | '<' | '>' | '|' => '_',
        c if c < ' ' => ' ',
        c => c,
    }).collect();
    t.trim().trim_end_matches('.').to_string()
}

fn dos_name(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let s: String = if c.len() > 16 { c[..13].iter().chain(&c[c.len() - 3..]).collect() } else { s.to_string() };
    s.chars().map(|c| if " /\\()[]{}.!@%^*~<>|:?'\"".contains(c) || c < ' ' { '_' } else { c }).collect()
}

impl Mra {
    pub fn parse(bytes: &[u8]) -> Result<Mra> {
        let text = match std::str::from_utf8(bytes) {
            Ok(t) => t.to_string(),
            Err(_) => bytes.iter().map(|&b| b as char).collect(), // starší popisy bývají v Latin-1
        };
        // Komentáře v popisech často porušují XML (obsahují „--“), proto jdou pryč předem.
        let text = strip_comments(text.trim_start_matches('\u{feff}').trim());
        let opt = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 200_000 };
        let text = text.trim();
        let fixed = repair(text);
        let doc = match roxmltree::Document::parse_with_options(text, opt) {
            Ok(d) => d,
            Err(e) => roxmltree::Document::parse_with_options(&fixed, opt)
                .map_err(|_| anyhow::anyhow!(tr!("neplatné XML: {e}", "invalid XML: {e}")))?,
        };
        let root = doc.root_element();
        if !root.tag_name().name().eq_ignore_ascii_case("misterromdescription") {
            bail!("{}", tr!("není to popis arkádové hry", "not an arcade game description"));
        }
        let mut m = Mra::default();
        for n in root.children().filter(Node::is_element) {
            match n.tag_name().name() {
                "name" => m.name = opt_text(n),
                "setname" => m.setname = opt_text(n),
                "mameversion" => m.mameversion = opt_text(n),
                "year" => m.year = opt_text(n),
                "manufacturer" => m.manufacturer = opt_text(n),
                "category" => m.category = m.category.take().or(opt_text(n)),
                "rbf" => {
                    m.rbf = opt_text(n);
                    m.rbf_alt = n.attribute("alt").map(str::to_string);
                }
                "nvram" if number(n.attribute("size").unwrap_or("0")) != 0 => m.nvram = Some(number(n.attribute("index").unwrap_or("0"))),
                "buttons" => m.buttons = n.attribute("names").map(str::to_string),
                "switches" => {
                    m.base = number(n.attribute("base").unwrap_or("0"));
                    m.page_id = number(n.attribute("page_id").unwrap_or("0"));
                    m.page_name = n.attribute("page_name").map(str::to_string);
                    m.defaults = 0;
                    for (i, v) in n.attribute("default").unwrap_or("").split([',', ' ']).enumerate().take(4) {
                        let v = v.trim().trim_start_matches("0x").trim_start_matches("0X");
                        let Ok(v) = u64::from_str_radix(v, 16) else { break };
                        m.defaults |= if i == 0 { v } else { (v & 0xff) << (8 * i) };
                    }
                    m.dips = n.children().filter(|d| d.has_tag_name("dip")).map(|d| Dip {
                        bits: d.attribute("bits").unwrap_or("").to_string(),
                        name: d.attribute("name").unwrap_or("").to_string(),
                        ids: d.attribute("ids").map(str::to_string),
                        values: d.attribute("values").map(str::to_string),
                    }).collect();
                }
                _ => {}
            }
        }
        m.roms = root.descendants().filter(|n| n.has_tag_name("rom")).map(read_rom).collect();
        Ok(m)
    }

    /// Jádro, které hra potřebuje (malými písmeny, bez přípony).
    pub fn core(&self) -> Option<String> {
        self.rbf_alt.as_ref().or(self.rbf.as_ref()).map(|r| r.trim().to_lowercase())
    }

    pub fn title(&self, file: &str) -> String {
        self.name.clone().unwrap_or_else(|| file.to_string())
    }

    pub fn arc_file(&self, file: &str) -> String {
        format!("{}.arc", fat_name(&self.title(file)))
    }

    pub fn rom_base(&self, file: &str) -> String {
        dos_name(self.setname.as_deref().unwrap_or(file))
    }

    /// Hlavní ROM: první s indexem 0, kterou jde z dostupných souborů složit, jinak první.
    pub fn main_rom(&self, set: &RomSet) -> Option<&Rom> {
        let mut it = self.roms.iter().filter(|r| r.index == 0);
        let first = it.next()?;
        if missing_parts(first, set).is_empty() {
            return Some(first);
        }
        it.find(|r| !r.pieces.is_empty() && missing_parts(r, set).is_empty()).or(Some(first))
    }

    /// Doplní součty a zipy k souborům, u kterých je popis neuvádí.
    pub fn complete(&mut self, known: &HashMap<String, crate::config::RomPart>) {
        let hex = |s: &String| u32::from_str_radix(s, 16).ok();
        for r in &mut self.roms {
            for p in r.pieces.iter_mut().flat_map(|x| match x { Piece::Part(p) => std::slice::from_mut(p), Piece::Group { parts, .. } => parts.as_mut_slice() }) {
                let Some(k) = p.name.as_ref().filter(|_| p.crcs.is_empty()).and_then(|n| known.get(n)) else { continue };
                p.crcs = hex(&k.crc).into_iter().collect();
                p.join = k.join.iter().filter_map(hex).collect();
                p.usual = k.zips.clone();
                for z in &k.zips {
                    if !r.zips.iter().any(|x| x.eq_ignore_ascii_case(z)) { r.zips.push(z.clone()); }
                }
            }
        }
    }

    pub fn nvram_rom(&self) -> Option<&Rom> {
        let i = self.nvram?;
        self.roms.iter().find(|r| r.index == i)
    }

    /// Text souboru ARC. `rbf` přepíše název jádra, když se na kartě jmenuje jinak.
    pub fn arc(&self, rom_base: &str, rbf: Option<&str>) -> String {
        let mut o = String::from("[ARC]\n");
        let cut = |s: String| -> String {
            if s.len() < 256 { return s; }
            let mut e = 255;
            while !s.is_char_boundary(e) { e -= 1; }
            s[..e].to_string()
        };
        let mod_ = self.roms.iter().find(|r| r.index == 1).and_then(|r| match &r.pieces[..] {
            [Piece::Part(p)] => p.data.as_ref().and_then(|d| d.first().copied()),
            _ => None,
        }).unwrap_or(0);
        if let Some(r) = rbf.or(self.rbf_alt.as_deref()).or(self.rbf.as_deref()) {
            o += &cut(format!("RBF={}\n", r.to_ascii_uppercase()));
            o += &format!("MOD={mod_}\n");
        }
        o += &cut(format!("NAME={}\n", rom_base.to_ascii_uppercase()));
        if !self.dips.is_empty() && self.defaults != 0 {
            o += &format!("DEFAULT=0x{:X}\n", self.defaults.wrapping_shl(self.base as u32));
        }
        if let (true, Some(n)) = (self.page_id != 0, &self.page_name) {
            o += &cut(format!("CONF=\"P{},{}\"\n", self.page_id, n));
        }
        for d in &self.dips {
            if d.name.to_lowercase().contains("unused") {
                continue;
            }
            let Some(bits) = self.dip_bits(d) else { continue };
            let line = match &d.ids {
                None => format!("CONF=\"{bits},{}\"\n", d.name),
                Some(ids) => {
                    if ids_too_long(&d.name, ids) {
                        continue;
                    }
                    let ids = d.values.as_deref().and_then(|v| reorder(ids, v)).unwrap_or_else(|| ids.clone());
                    format!("CONF=\"{bits},{},{ids}\"\n", d.name)
                }
            };
            if line.len() < 256 {
                o += &line;
            }
        }
        if let Some(b) = &self.buttons {
            o += &cut(format!("BUTTONS=\"{b}\"\n"));
        }
        o
    }

    fn dip_bits(&self, d: &Dip) -> Option<String> {
        let mut bits = String::new();
        for t in d.bits.split(',').filter(|t| !t.is_empty()) {
            let c = number(t) + self.base;
            bits.push(match c {
                0..=9 => (b'0' + c as u8) as char,
                10..=35 => (b'A' + c as u8 - 10) as char,
                36..=61 => (b'a' + c as u8 - 36) as char,
                _ => return None,
            });
        }
        if d.ids.is_none() && bits.len() > 1 {
            return None;
        }
        let kind = if d.ids.is_some() { 'O' } else { 'T' };
        Some(if (1..=9).contains(&self.page_id) { format!("P{}{kind}{bits}", self.page_id) } else { format!("{kind}{bits}") })
    }
}

fn ids_too_long(name: &str, ids: &str) -> bool {
    let mut total = name.len();
    ids.split(',').filter(|t| !t.is_empty()).any(|t| {
        total += t.len() + 1;
        total > 128 || name.len() + t.len() > 25
    })
}

fn reorder(ids: &str, values: &str) -> Option<String> {
    let all: Vec<&str> = ids.split(',').collect();
    let order: Vec<usize> = values.split(',').map(|v| usize_of(v)).collect();
    if order.len() > 16 || order.iter().any(|v| *v >= all.len()) {
        return None;
    }
    Some(order.iter().map(|&i| all.get(i).copied().unwrap_or("")).collect::<Vec<_>>().join(","))
}

/// Soubor uvnitř zipu.
#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub zip: Arc<Place>,
    pub index: usize,
    pub name: String,
    pub crc: u32,
    pub size: u64,
}

/// Místo zipu: soubor na disku, nebo zip uvnitř většího zipu (jeho pořadí v něm).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub path: PathBuf,
    pub inner: Option<usize>,
}

impl From<&Path> for Place {
    fn from(p: &Path) -> Self {
        Place { path: p.to_path_buf(), inner: None }
    }
}

/// Přečte jen obsah zipu, data se nerozbalují.
pub fn list_zip(at: impl Into<Place>) -> Result<Vec<ZipEntry>> {
    let at = Arc::new(at.into());
    let mut z = open_zip(&at).with_context(|| tr!("Poškozený zip {}", "Damaged zip {}", at.path.display()))?;
    let mut v = Vec::new();
    for i in 0..z.len() {
        let e = z.by_index_raw(i)?;
        if e.is_file() {
            v.push(ZipEntry { zip: at.clone(), index: i, name: e.name().to_string(), crc: e.crc32(), size: e.size() });
        }
    }
    Ok(v)
}

/// Zipy uvnitř zipu: pořadí a název. Čte se jen seznam na konci souboru, takže je to rychlé i u velkých balíků.
pub fn nested_zips(path: &Path) -> Result<Vec<(usize, String)>> {
    let z = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
    Ok((0..z.len()).filter_map(|i| {
        let n = z.name_for_index(i)?;
        let name = n.rsplit(['/', '\\']).next()?;
        name.to_lowercase().ends_with(".zip").then(|| (i, name.to_string()))
    }).collect())
}

pub(crate) trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}
type Archive = zip::ZipArchive<Box<dyn Source>>;

/// Otevřený velký zip a naposledy rozbalené zipy z něj, aby se nerozbalovaly pro každý soubor hry znovu.
#[derive(Default)]
struct Packs {
    open: HashMap<PathBuf, zip::ZipArchive<BufReader<File>>>,
    data: VecDeque<(Place, Arc<[u8]>)>,
}
static PACKS: Mutex<Option<Packs>> = Mutex::new(None);

/// Zavře velké zipy. Jinak by nešel bezpečně odpojit disk, na kterém leží.
pub fn close_packs() {
    *PACKS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn open_zip(at: &Place) -> Result<Archive> {
    const INNER: u64 = 1 << 30;
    const KEEP: usize = 256 << 20;
    let Some(i) = at.inner else {
        return Ok(zip::ZipArchive::new(Box::new(BufReader::new(File::open(&at.path)?)) as Box<dyn Source>)?);
    };
    let mut lock = PACKS.lock().unwrap_or_else(|e| e.into_inner());
    let packs = lock.get_or_insert_with(Packs::default);
    if let Some((_, d)) = packs.data.iter().find(|x| x.0 == *at) {
        return Ok(zip::ZipArchive::new(Box::new(Cursor::new(d.clone())) as Box<dyn Source>)?);
    }
    if !packs.open.contains_key(&at.path) {
        packs.open.insert(at.path.clone(), zip::ZipArchive::new(BufReader::new(File::open(&at.path)?))?);
    }
    let mut e = packs.open.get_mut(&at.path).unwrap().by_index(i)?;
    if e.compression() == zip::CompressionMethod::Stored {
        // Nekomprimovaný vnitřní zip jde číst rovnou na místě.
        let part = Window { start: e.data_start(), len: e.size(), pos: 0, file: File::open(&at.path)? };
        return Ok(zip::ZipArchive::new(Box::new(BufReader::new(part)) as Box<dyn Source>)?);
    }
    if e.size() > INNER {
        bail!("{}", tr!("{} je nečekaně velký", "{} is unexpectedly large", e.name()));
    }
    let mut d = Vec::new();
    e.by_ref().take(INNER).read_to_end(&mut d)?;
    drop(e);
    let d: Arc<[u8]> = d.into();
    packs.data.push_front((at.clone(), d.clone()));
    while packs.data.len() > 1 && packs.data.iter().map(|x| x.1.len()).sum::<usize>() > KEEP {
        packs.data.pop_back();
    }
    Ok(zip::ZipArchive::new(Box::new(Cursor::new(d)) as Box<dyn Source>)?)
}

/// Výřez souboru, který se tváří jako samostatný soubor.
struct Window {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}
impl Read for Window {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.len.saturating_sub(self.pos)).min(b.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(self.start + self.pos))?;
        let n = self.file.read(&mut b[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let p = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        };
        self.pos = p.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}

/// Soubory ze všech zipů, které hra uvádí, v pořadí podle MRA.
#[derive(Default)]
pub struct RomSet {
    pub files: Vec<ZipEntry>,
}

impl RomSet {
    /// Soubor je určený kontrolním součtem CRC a přesně takový se našel, nebo je celý zapsaný v popisu.
    fn exact(&self, p: &Part) -> bool {
        if p.name.is_none() && p.crcs.is_empty() { return true }
        p.crcs.iter().any(|c| self.files.iter().any(|f| f.crc == *c)) || self.pieces(p).is_some()
    }

    fn find(&self, p: &Part) -> Option<&ZipEntry> {
        let by_crc = p.crcs.iter().find_map(|c| self.files.iter().find(|f| f.crc == *c));
        by_crc.or_else(|| p.name.as_ref().and_then(|n| self.files.iter().find(|f| f.name == *n)))
    }

    /// Soubory, které se našly jen podle názvu a kontrolní součet mají jiný. Nejspíš jsou z jiné verze hry.
    pub fn differing(&self, rom: &Rom) -> Vec<String> {
        parts(rom).filter(|p| !p.crcs.is_empty() && p.data.is_none() && !self.exact(p)).filter_map(|p| self.find(p)).map(|e| e.name.clone()).collect()
    }

    /// Kusy, ze kterých jde soubor spojit. Jen když jsou všechny.
    fn pieces(&self, p: &Part) -> Option<Vec<&ZipEntry>> {
        if p.join.is_empty() { return None }
        p.join.iter().map(|c| self.files.iter().find(|f| f.crc == *c)).collect()
    }

    /// Velikost souboru, když je celý nebo jde spojit.
    fn size(&self, p: &Part) -> Option<u64> {
        self.find(p).map(|e| e.size).or_else(|| Some(self.pieces(p)?.iter().map(|e| e.size).sum()))
    }

    fn load(&self, p: &Part) -> Result<Vec<u8>> {
        if let (None, Some(v)) = (self.find(p), self.pieces(p)) {
            let mut out = Vec::new();
            for e in v { out.extend(Self::unzip(e)?); }
            return Ok(out);
        }
        if let Some(e) = self.find(p) {
            return Self::unzip(e);
        }
        p.data.clone().with_context(|| tr!("chybí {}", "missing {}", describe(p)))
    }

    fn unzip(e: &ZipEntry) -> Result<Vec<u8>> {
        if e.size > 256 << 20 {
            bail!("{}", tr!("{} je nečekaně velký", "{} is unexpectedly large", e.name));
        }
        let mut z = open_zip(&e.zip)?;
        let mut out = Vec::with_capacity(e.size as usize);
        z.by_index(e.index)?.take(e.size + 1).read_to_end(&mut out)?;
        if out.len() as u64 != e.size {
            bail!("{}", tr!("{} v {} je poškozený", "{} in {} is damaged", e.name, e.zip.path.display()));
        }
        Ok(out)
    }
}

pub fn describe(p: &Part) -> String {
    match (&p.name, p.crcs.first()) {
        (Some(n), Some(c)) => format!("{n} (CRC {c:08x})"),
        (Some(n), None) => n.clone(),
        (None, Some(c)) => format!("CRC {c:08x}"),
        _ => tr!("prázdná část", "empty part"),
    }
}

/// Všechny části ROM, i ty ve skupinách.
pub fn parts(rom: &Rom) -> impl Iterator<Item = &Part> {
    rom.pieces.iter().flat_map(|x| match x {
        Piece::Part(p) => std::slice::from_ref(p),
        Piece::Group { parts, .. } => parts.as_slice(),
    })
}

pub fn missing_parts(rom: &Rom, set: &RomSet) -> Vec<String> {
    let mut v = Vec::new();
    let mut check = |p: &Part| {
        if (p.name.is_some() || !p.crcs.is_empty()) && p.data.is_none() && set.size(p).is_none() {
            v.push(if p.usual.is_empty() { describe(p) } else { tr!("{} bývá v {}", "{} is usually in {}", describe(p), p.usual.join(tr!(" nebo ", " or ").as_str())) });
        }
    };
    for x in &rom.pieces {
        match x {
            Piece::Part(p) => check(p),
            Piece::Group { parts, .. } => parts.iter().for_each(&mut check),
        }
    }
    v.dedup();
    v
}

/// Kolik bajtů dají jen dostupné části, chybějící se počítají jako prázdné. Úplná ROM je vždycky větší.
pub fn partial_size(rom: &Rom, set: &RomSet) -> u64 {
    let part = |p: &Part| {
        let full = set.size(p).or(p.data.as_ref().map(|d| d.len() as u64)).unwrap_or(0);
        let rest = full.saturating_sub(p.offset as u64);
        if p.length > 0 { rest.min(p.length as u64) } else { rest }
    };
    rom.pieces.iter().map(|x| match x {
        Piece::Part(p) => part(p) * p.repeat.max(1) as u64,
        Piece::Group { repeat, parts, .. } => parts.iter().map(part).sum::<u64>() * (*repeat).max(1) as u64,
    }).sum()
}

/// Velikost výsledné ROM bez čtení dat. None, když něco chybí.
pub fn rom_size(rom: &Rom, set: &RomSet) -> Option<u64> {
    if !missing_parts(rom, set).is_empty() {
        return None;
    }
    let full = |p: &Part| set.size(p).unwrap_or(p.data.as_ref().map_or(0, |d| d.len() as u64));
    let mut n = 0u64;
    for x in &rom.pieces {
        n += match x {
            Piece::Part(p) => {
                let rest = full(p).saturating_sub(p.offset as u64);
                (if p.length > 0 { rest.min(p.length as u64) } else { rest }) * p.repeat.max(1) as u64
            }
            Piece::Group { repeat, parts, .. } => parts.iter().map(|p| {
                if p.length > 0 { p.length as u64 } else { full(p).saturating_sub(p.offset as u64) }
            }).sum::<u64>() * (*repeat).max(1) as u64,
        };
    }
    Some(rom.patches.iter().map(|(o, d)| (o + d.len()) as u64).fold(n, u64::max))
}

/// Složí ROM. Druhá hodnota je upozornění na nesouhlasící MD5.
pub fn build_rom(rom: &Rom, set: &RomSet) -> Result<(Vec<u8>, Option<String>)> {
    const LIMIT: usize = 512 << 20;
    let mut out: Vec<u8> = Vec::new();
    for x in &rom.pieces {
        match x {
            Piece::Part(p) => {
                if p.name.is_none() && p.crcs.is_empty() && p.data.is_none() {
                    continue;
                }
                let d = set.load(p)?;
                if p.offset >= d.len() {
                    continue;
                }
                let rest = &d[p.offset..];
                let s = if p.length > 0 && p.length < rest.len() { &rest[..p.length] } else { rest };
                let n = p.repeat.max(1);
                if out.len().saturating_add(s.len().saturating_mul(n)) > LIMIT {
                    bail!("{}", tr!("ROM by byla nesmyslně velká", "the ROM would be absurdly large"));
                }
                for _ in 0..n {
                    out.extend_from_slice(s);
                }
            }
            Piece::Group { width, repeat, interleaved, parts } => {
                if !interleaved {
                    bail!("{}", tr!("neprokládané skupiny nejsou podporované", "non-interleaved groups are not supported"));
                }
                if parts.is_empty() {
                    continue;
                }
                let g = interleave(width / 8, parts, set)?;
                let n = (*repeat).max(1);
                if out.len().saturating_add(g.len().saturating_mul(n)) > LIMIT {
                    bail!("{}", tr!("ROM by byla nesmyslně velká", "the ROM would be absurdly large"));
                }
                for _ in 0..n {
                    out.extend_from_slice(&g);
                }
            }
        }
    }
    let warn = rom.md5.as_ref().and_then(|want| {
        let got = crate::github::hex(&Md5::digest(&out));
        let sure = rom.pieces.iter().all(|x| match x {
            Piece::Part(p) => set.exact(p),
            Piece::Group { parts, .. } => parts.iter().all(|p| set.exact(p)),
        });
        if sure && *want != got {
            return Some(tr!("nic nesháněj, všechny soubory hry sedí podle CRC. Jen popis hry uvádí pro celou ROM jiný kontrolní součet (MD5).",
                "nothing to look for, all game files match by CRC. Only the game description lists a different checksum (MD5) for the whole ROM."));
        }
        (*want != got).then(|| tr!("kontrolní součet MD5 nesouhlasí (je {got}, má být {want})", "MD5 mismatch (got {got}, expected {want})"))
    });
    for (off, d) in &rom.patches {
        let end = off.checked_add(d.len()).filter(|e| *e <= LIMIT).with_context(|| tr!("oprava míří mimo ROM", "a patch points outside the ROM"))?;
        if out.len() < end {
            out.resize(end, 0);
        }
        out[*off..end].copy_from_slice(d);
    }
    Ok((out, warn))
}

fn interleave(width: usize, parts: &[Part], set: &RomSet) -> Result<Vec<u8>> {
    let mut src = Vec::new();
    for p in parts {
        let mut d = set.load(p)?;
        if p.offset.saturating_add(p.length) > d.len() {
            bail!("{}", tr!("výřez přesahuje velikost {}", "the slice exceeds {}", describe(p)));
        }
        d.drain(..p.offset);
        if p.length > 0 {
            d.truncate(p.length);
        }
        let pat: Vec<usize> = p.pattern.as_deref().unwrap_or(b"0").iter().map(|c| c.wrapping_sub(b'0') as usize).collect();
        if pat.is_empty() || pat.iter().any(|o| *o >= pat.len()) {
            bail!("{}", tr!("neplatné prokládání u {}", "invalid interleaving in {}", describe(p)));
        }
        src.push((d, pat));
    }
    let n = src[0].0.len() / src[0].1.len();
    if src.iter().any(|(d, p)| d.len() / p.len() != n) {
        bail!("{}", tr!("prokládané části nemají stejnou velikost", "interleaved parts differ in size"));
    }
    if src.iter().map(|x| x.1.len()).sum::<usize>() != width {
        bail!("{}", tr!("šířka prokládání nesouhlasí", "interleave width mismatch"));
    }
    let mut out = Vec::with_capacity(n * width);
    for i in 0..n {
        for (d, p) in &src {
            out.extend(p.iter().map(|o| d[i * p.len() + o]));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repairs_sloppy_xml() {
        let t = "<misterromdescription><name>A & B</name><rbf>x</rbf><switches default=\"01\" base=8><dip bits=\"1\" name=\"S\"ids=\"On,Off\"/></switches>\
                 <rom index=0><part repeat=4>AB</part></rom>";
        let m = Mra::parse(t.as_bytes()).unwrap();
        assert_eq!(m.name.as_deref(), Some("A & B"));
        assert!(m.arc("x", None).contains("DEFAULT=0x100\nCONF=\"O9,S,On,Off\""), "{}", m.arc("x", None));
        assert_eq!(build_rom(&m.roms[0], &RomSet::default()).unwrap().0, vec![0xAB; 4]);
    }
    #[test]
    fn joins_split_file() {
        use std::io::Write;
        let f = std::env::temp_dir().join(format!("cardkit-join-{}.zip", std::process::id()));
        let mut z = zip::ZipWriter::new(File::create(&f).unwrap());
        for (n, d) in [("b.ic17", b"5678"), ("a.ic18", b"1234")] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(d).unwrap();
        }
        z.finish().unwrap();
        let mut m = Mra::parse(b"<misterromdescription><rom index=\"0\" zip=\"a.zip\"><part name=\"cely.rom\"/></rom></misterromdescription>").unwrap();
        let mut set = RomSet { files: list_zip(f.as_path()).unwrap() };
        assert_eq!(rom_size(&m.roms[0], &set), None);
        let crc = |n: &str| format!("{:08x}", set.files.iter().find(|x| x.name == n).unwrap().crc);
        let known = crate::config::RomPart { crc: "00000001".into(), zips: vec!["b.zip".into()], join: vec![crc("a.ic18"), crc("b.ic17")] };
        m.complete(&HashMap::from([("cely.rom".to_string(), known)]));
        assert_eq!(m.roms[0].zips, ["a.zip", "b.zip"]);
        assert_eq!(rom_size(&m.roms[0], &set), Some(8));
        assert_eq!(build_rom(&m.roms[0], &set).unwrap().0, b"12345678");
        set.files.pop();
        assert_eq!(rom_size(&m.roms[0], &set), None);
        close_packs();
        std::fs::remove_file(&f).unwrap();
    }
    #[test]
    fn partial_rom_counts_only_what_is_there() {
        let t = "<misterromdescription><rom index=\"0\" zip=\"a.zip\"><part repeat=\"16\">FF</part><part name=\"chybi.bin\" crc=\"12345678\" length=\"8\"/><part>01 02</part></rom></misterromdescription>";
        let m = Mra::parse(t.as_bytes()).unwrap();
        assert_eq!(rom_size(&m.roms[0], &RomSet::default()), None);
        assert_eq!(partial_size(&m.roms[0], &RomSet::default()), 18);
    }
}
