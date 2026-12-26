//! Archivy 7z a rar ve složkách s hrami. Čte je `tar`, který je součástí Windows.
//! Rozbalí se jen to, co hry potřebují, a výsledek zůstane v mezipaměti pro příště.
use crate::github::hex;
use crate::{tr, win, Progress};
use anyhow::{bail, Context, Result};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// Tolik místa musí na disku s mezipamětí vždycky zůstat.
const RESERVE: u64 = 2 << 30;

/// Druhé a další díly rozděleného archivu se samostatně nečtou.
pub fn is_archive(name: &str) -> bool {
    let n = name.to_lowercase();
    let part = n.strip_suffix(".rar").and_then(|x| x.rsplit_once(".part")).and_then(|x| x.1.parse::<u32>().ok());
    n.ends_with(".7z") || (n.ends_with(".rar") && part.unwrap_or(1) == 1)
}

/// Složka v mezipaměti pro jeden archiv. Po změně archivu vyjde jiná.
pub fn spot(store: &Path, file: &Path) -> Result<PathBuf> {
    let m = file.metadata()?;
    let t = m.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    Ok(store.join(hex(&Sha1::digest(format!("{}|{}|{t}", file.display().to_string().to_lowercase(), m.len())))))
}

/// Vrátí zipy her z archivu. Archiv s jednou hrou (ddragon.7z) se převede na zip, z balíku se vyberou jen potřebné.
pub fn zips(file: &Path, dir: &Path, wanted: &HashSet<String>, p: &Progress) -> Result<Vec<PathBuf>> {
    let (list, out, tmp) = (dir.join("obsah.txt"), dir.join("zipy"), dir.join("rozbalene"));
    std::fs::create_dir_all(&out)?;
    if !list.exists() {
        let t = dir.join("obsah.cast");
        run(&["-tf".as_ref(), file.as_os_str()], &t, dir, p)?;
        std::fs::rename(&t, &list)?;
    }
    let text = String::from_utf8_lossy(&std::fs::read(&list)?).to_string();
    let base = |l: &str| l.rsplit('/').next().unwrap_or("").to_string();
    let packed: Vec<&str> = text.lines().filter(|l| l.to_lowercase().ends_with(".zip")).collect();
    let single = format!("{}.zip", file.file_stem().unwrap_or_default().to_string_lossy().to_lowercase());
    let _ = std::fs::remove_dir_all(&tmp);
    if packed.is_empty() {
        let zip = out.join(&single);
        if wanted.contains(&single) && !zip.exists() {
            std::fs::create_dir_all(&tmp)?;
            run(&["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), tmp.as_os_str()], &dir.join("vypis.txt"), dir, p)?;
            let part = dir.join("hra.cast");
            pack(&tmp, &part, single.trim_end_matches(".zip"))?;
            std::fs::rename(&part, &zip)?;
        }
    } else {
        let need: Vec<&str> = packed.into_iter().filter(|l| { let n = base(l).to_lowercase(); wanted.contains(&n) && !out.join(&n).exists() }).collect();
        if !need.is_empty() {
            std::fs::create_dir_all(&tmp)?;
            let names = dir.join("vyber.txt");
            std::fs::write(&names, need.iter().map(|l| pattern(l) + "\n").collect::<String>())?;
            run(&["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), tmp.as_os_str(), "-T".as_ref(), names.as_os_str()], &dir.join("vypis.txt"), dir, p)?;
            for f in files(&tmp)? {
                std::fs::rename(&f, out.join(f.file_name().unwrap().to_string_lossy().to_lowercase()))?;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    files(&out)
}

/// Projde celý archiv bez ohledu na názvy. Vrátí zipy, ve kterých je aspoň jeden soubor s hledaným součtem CRC.
/// Seznam součtů zůstane uložený, takže archiv bez užitku se příště už nerozbaluje.
pub fn contents(file: &Path, dir: &Path, needed: &HashSet<u32>, p: &Progress) -> Result<Vec<PathBuf>> {
    const LIMIT: u64 = 8 << 30;
    let (sums, out, tmp) = (dir.join("soucty.txt"), dir.join("zipy"), dir.join("rozbalene"));
    let hit = |t: &str| t.lines().filter_map(|l| u32::from_str_radix(l, 16).ok()).any(|c| needed.contains(&c));
    if let Ok(t) = std::fs::read_to_string(&sums) {
        if !hit(&t) { return Ok(vec![]) }
        if out.is_dir() { return files(&out) }
    }
    let size: u64 = list(file, dir, p)?.iter().map(|x| x.1).sum();
    // Místo je potřeba dvakrát: na rozbalené soubory a na zip z nich.
    if size > LIMIT || win::free_space(dir).1 < size * 2 + RESERVE {
        bail!("{}", tr!("po rozbalení má {}, to je moc", "it is {} when unpacked, which is too much", crate::human_size(size)));
    }
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&tmp)?;
    std::fs::create_dir_all(&out)?;
    let done = (|| -> Result<Vec<PathBuf>> {
        run(&["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), tmp.as_os_str()], &dir.join("vypis.txt"), dir, p)?;
        for (i, f) in files(&tmp)?.into_iter().enumerate() {
            if f.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) { std::fs::rename(&f, out.join(format!("{i}.zip")))?; }
        }
        if !files(&tmp)?.is_empty() { pack(&tmp, &out.join("volne.zip"), "")?; }
        let (mut text, mut good) = (String::new(), Vec::new());
        for z in files(&out)? {
            let t: String = crate::mra::list_zip(z.as_path()).unwrap_or_default().iter().map(|e| format!("{:08x}\n", e.crc)).collect();
            if hit(&t) { good.push(z) } else { std::fs::remove_file(&z)? }
            text += &t;
        }
        std::fs::write(&sums, text)?;
        Ok(good)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    if done.as_ref().map_or(true, |v| v.is_empty()) { let _ = std::fs::remove_dir_all(&out); }
    done
}

/// Obsah archivu: název tak, jak ho vypsal tar, a velikost.
pub fn list(file: &Path, dir: &Path, p: &Progress) -> Result<Vec<(String, u64)>> {
    std::fs::create_dir_all(dir)?;
    let out = dir.join("obsah.cast");
    let read = |how: &str| -> Result<Vec<String>> {
        run(&[how.as_ref(), file.as_os_str()], &out, dir, p)?;
        Ok(win::from_ansi(&std::fs::read(&out)?).lines().map(String::from).collect())
    };
    // Velikosti jsou jen v podrobném výpisu, názvy se z něj ale spolehlivě oddělit nedají.
    let (names, long) = (read("-tf")?, read("-tvf")?);
    let _ = std::fs::remove_file(&out);
    if names.len() != long.len() {
        bail!("{}", tr!("nejde přečíst obsah", "cannot read its contents"));
    }
    Ok(names.into_iter().zip(long).filter(|(n, l)| !n.ends_with('/') && l.starts_with('-')).map(|(n, l)| {
        let size = l.split_whitespace().nth(4).and_then(|x| x.parse().ok()).unwrap_or(0);
        (n, size)
    }).collect())
}

/// Rozbalí vybrané soubory do `dir` a vrátí, kde který leží.
pub fn take(file: &Path, names: &[String], dir: &Path, p: &Progress) -> Result<HashMap<String, PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let (sel, tmp) = (dir.join("vyber.txt"), dir.join("rozbalene"));
    std::fs::create_dir_all(&tmp)?;
    std::fs::write(&sel, names.iter().map(|l| pattern(l) + "\n").collect::<String>())?;
    run(&["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), tmp.as_os_str(), "-T".as_ref(), sel.as_os_str()], &dir.join("vypis.txt"), dir, p)?;
    // Windows při rozbalení nahrazuje znaky, které v názvu souboru být nesmí.
    let key = |s: &str| s.replace('\\', "/").trim_start_matches("./").to_lowercase().replace(['<', '>', ':', '"', '|', '?', '*'], "_");
    let have: HashMap<String, PathBuf> = files(&tmp)?.into_iter().filter_map(|f| Some((key(&f.strip_prefix(&tmp).ok()?.to_string_lossy()), f))).collect();
    Ok(names.iter().filter_map(|n| Some((n.clone(), have.get(&key(n))?.clone()))).collect())
}

/// Vzor pro výběr souboru. Názvy složek v archivu mohou mít diakritiku, proto se nahradí hvězdičkou.
fn pattern(line: &str) -> String {
    let (dir, name) = line.rsplit_once('/').map_or((false, line), |x| (true, x.1));
    let mut s = String::from(if dir { "*/" } else { "" });
    for c in name.chars() {
        if "*?[]\\".contains(c) {
            s.push('\\');
        }
        s.push(if c.is_ascii() { c } else { '*' });
    }
    s
}

fn files(d: &Path) -> Result<Vec<PathBuf>> {
    let mut v = Vec::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let t = e.file_type()?;
            if t.is_dir() { todo.push(e.path()) } else if t.is_file() { v.push(e.path()) }
        }
    }
    v.sort();
    Ok(v)
}

fn pack(from: &Path, to: &Path, stem: &str) -> Result<()> {
    let mut z = zip::ZipWriter::new(std::fs::File::create(to)?);
    let how = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
    let all = files(from)?;
    // Podsložky rozlišují verze hry, proto zůstanou. Vynechá se jen složka, která obaluje celý archiv.
    let first = |f: &PathBuf| f.strip_prefix(from).ok().and_then(|r| r.parent()?.components().next()).map(|c| c.as_os_str().to_owned());
    let top = all.first().and_then(first).filter(|t| (stem.is_empty() || t.to_string_lossy().eq_ignore_ascii_case(stem)) && all.iter().all(|f| first(f).as_ref() == Some(t)));
    let base = top.map_or(from.to_path_buf(), |t| from.join(t));
    for f in all {
        z.start_file(f.strip_prefix(&base)?.to_string_lossy().replace('\\', "/"), how)?;
        std::io::copy(&mut std::fs::File::open(&f)?, &mut z)?;
    }
    z.finish()?;
    Ok(())
}

fn run(args: &[&std::ffi::OsStr], output: &Path, dir: &Path, p: &Progress) -> Result<()> {
    let err = dir.join("chyby.txt");
    let mut c = win::tar()?.args(args).stdin(Stdio::null()).stdout(std::fs::File::create(output)?).stderr(std::fs::File::create(&err)?)
        .spawn().with_context(|| tr!("nejde spustit tar z Windows", "cannot run tar from Windows"))?;
    let mut n = 0u32;
    let status = loop {
        if let Some(s) = c.try_wait()? {
            break s;
        }
        let stop = if let Err(e) = p.check() { Some(e) } else if n % 40 == 39 && win::free_space(dir).1 < RESERVE {
            Some(anyhow::anyhow!(tr!("na disku dochází místo", "the disk is running out of space")))
        } else { None };
        if let Some(e) = stop {
            let _ = c.kill();
            let _ = c.wait();
            return Err(e);
        }
        n += 1;
        std::thread::sleep(Duration::from_millis(if n < 20 { 5 } else { 50 }));
    };
    if !status.success() {
        let t = String::from_utf8_lossy(&std::fs::read(&err).unwrap_or_default()).to_string();
        let t = t.lines().next().unwrap_or("").trim_start_matches("tar.exe: ").to_string();
        bail!("{}", tr!("Windows ho neumí přečíst, rozbal ho ručně ({t})", "Windows cannot read it, unpack it yourself ({t})"));
    }
    Ok(())
}
