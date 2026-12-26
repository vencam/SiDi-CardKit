//! Dodání systémového souboru do kořene karty: ze zipu, z vybraného souboru nebo z repozitáře projektu.
use crate::config::Requirement;
use crate::github::{ext_of, git_sha_file, Hub};
use crate::{tr, Progress};
use anyhow::{bail, Context, Result};
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// Vnitřní zip se čte do paměti, větší už to být nemůže.
const INNER: u64 = 512 << 20;

/// Cesta k souboru v zipu: pořadí položky, případně ještě pořadí ve vnitřním zipu.
/// Vnitřní zip se otevírá, jen když se jmenuje podobně jako hledaný soubor (TSConf.vhd.zip).
fn locate<R: Read + Seek>(z: &mut ZipArchive<R>, r: &Requirement) -> Option<(usize, Option<usize>)> {
    let stem = r.file.to_lowercase().split('.').next().unwrap_or("").to_string();
    let mut inner = Vec::new();
    for i in 0..z.len() {
        let Ok(f) = z.by_index_raw(i) else { continue };
        let base = f.name().rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        if named(&base, r) && f.size() > 0 {
            return Some((i, None));
        }
        if ext_of(&base) == "zip" && base.starts_with(&stem) && f.size() <= INNER {
            inner.push(i);
        }
    }
    inner.into_iter().take(5).find_map(|i| {
        let mut v = open_inner(z, i).ok()?;
        (0..v.len()).find(|k| v.by_index_raw(*k).is_ok_and(|f| f.size() > 0 && named(f.name().rsplit(['/', '\\']).next().unwrap_or(""), r))).map(|k| (i, Some(k)))
    })
}

fn named(base: &str, r: &Requirement) -> bool {
    base.eq_ignore_ascii_case(&r.file) || r.alias.iter().any(|a| base.eq_ignore_ascii_case(a))
}

fn holds(zip: &Path, r: &Requirement) -> bool {
    std::fs::File::open(zip).ok().and_then(|f| ZipArchive::new(std::io::BufReader::new(f)).ok()).is_some_and(|mut a| locate(&mut a, r).is_some())
}

/// Soubory ve složce vybrané uživatelem, i v podsložkách.
pub fn list(d: &Path, p: &Progress) -> Result<Vec<PathBuf>> {
    let (mut out, mut todo) = (Vec::new(), vec![(d.to_path_buf(), 0)]);
    while let Some((d, depth)) = todo.pop() {
        p.check()?;
        p.say(tr!("Hledám v {}", "Searching {}", d.display()), -1.0);
        let rd = match std::fs::read_dir(&d) { Ok(x) => x, Err(e) if depth == 0 => return Err(e.into()), Err(_) => continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && depth < 3 { todo.push((e.path(), depth + 1)); } else if t.is_file() { out.push(e.path()); }
        }
    }
    out.sort();
    Ok(out)
}

/// Najde mezi soubory ten požadovaný. Přednost má rozbalený se správnou velikostí, pak zip, ve kterém leží.
pub fn find(files: &[PathBuf], r: &Requirement) -> Option<PathBuf> {
    let base = |f: &PathBuf| f.file_name().unwrap_or_default().to_string_lossy().to_string();
    let fits = |f: &&PathBuf| f.metadata().is_ok_and(|m| m.len() > 0 && r.size.is_none_or(|s| s == m.len()));
    files.iter().filter(|f| named(&base(f), r)).find(fits).or_else(|| files.iter().find(|f| ext_of(&base(f)) == "zip" && holds(f, r))).cloned()
}

fn open_inner<R: Read + Seek>(z: &mut ZipArchive<R>, i: usize) -> Result<ZipArchive<Cursor<Vec<u8>>>> {
    let mut d = Vec::new();
    z.by_index(i)?.take(INNER).read_to_end(&mut d)?;
    Ok(ZipArchive::new(Cursor::new(d))?)
}

/// Najde mezi zipy v kořeni karty ten, ve kterém požadovaný soubor leží.
pub fn packed(root: &Path, zips: &[&str], r: &Requirement) -> Option<String> {
    zips.iter().find(|z| holds(&root.join(z), r)).map(|z| z.to_string())
}

/// Připraví soubor k zápisu. Ze zipu ho rozbalí do `tmp`, jiný soubor vrátí tak, jak je.
pub fn prepare(from: &Path, r: &Requirement, tmp: &Path, free: u64, p: &Progress) -> Result<PathBuf> {
    let mut head = [0; 2];
    let zip = std::fs::File::open(from).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"PK";
    let out = if zip {
        p.say(tr!("Rozbaluju {}", "Unpacking {}", r.file), -1.0);
        let mut z = ZipArchive::new(std::io::BufReader::new(std::fs::File::open(from)?))?;
        let Some((i, k)) = locate(&mut z, r) else {
            bail!("{}", tr!("V {} soubor {} není.", "{} does not contain {}.", from.display(), r.file));
        };
        std::fs::create_dir_all(tmp)?;
        let to = tmp.join(r.file.to_lowercase());
        match k {
            None => {
                let mut f = z.by_index(i)?;
                let n = f.size();
                copy(&mut f, n, &to, free, p)?
            }
            Some(k) => {
                let mut v = open_inner(&mut z, i)?;
                let mut f = v.by_index(k)?;
                let n = f.size();
                copy(&mut f, n, &to, free, p)?
            }
        }
        to
    } else {
        from.to_path_buf()
    };
    let n = out.metadata()?.len();
    if n == 0 || r.size.is_some_and(|s| s != n) {
        bail!("{}", match r.size {
            Some(s) => tr!("{} má mít {s} bajtů, tenhle má {n}. Je to jiný soubor.", "{} should have {s} bytes, this one has {n}. It is a different file.", r.file),
            None => tr!("Soubor je prázdný.", "The file is empty."),
        });
    }
    Ok(out)
}

fn copy(src: &mut impl Read, size: u64, to: &Path, free: u64, p: &Progress) -> Result<()> {
    if size > free {
        bail!("{}", tr!("Na kartě není dost místa.", "Not enough space on the card."));
    }
    let mut out = std::fs::File::create(to)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        p.check()?;
        let k = src.read(&mut buf)?;
        if k == 0 { break }
        n += k as u64;
        if n > size { bail!("{}", tr!("Zip je poškozený.", "The zip is damaged.")); }
        std::io::Write::write_all(&mut out, &buf[..k])?;
    }
    Ok(())
}

/// Stáhne volnou hru ze stránky projektu MAME. Uloží se, až když přijde celý a čitelný zip.
pub fn free_game(page: &str, dir: &Path, p: &Progress) -> Result<()> {
    const MAX: u64 = 64 << 20;
    let set = page.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if set.is_empty() || !set.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') { bail!("{page}") }
    p.say(tr!("Stahuju {set}.zip z webu MAME", "Downloading {set}.zip from the MAME site"), -1.0);
    let agent = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(native_tls::TlsConnector::new()?)).https_only(!cfg!(feature = "snapshot"))
        .timeout_connect(std::time::Duration::from_secs(15)).timeout_read(std::time::Duration::from_secs(60)).user_agent(crate::github::AGENT).build();
    let r = agent.get(&format!("{}/{set}.zip", page.trim_end_matches('/'))).call().map_err(|e| anyhow::anyhow!(match e {
        ureq::Error::Status(404, _) => tr!("Na webu MAME soubor {set}.zip není. Zkus otevřít stránku té hry.", "The MAME site does not have {set}.zip. Try opening the page of that game."),
        e => tr!("Web MAME neodpovídá: {e}", "The MAME site is not responding: {e}"),
    }))?;
    let mut b = Vec::new();
    r.into_reader().take(MAX).read_to_end(&mut b)?;
    p.check()?;
    if ZipArchive::new(Cursor::new(&b)).map_or(true, |z| z.is_empty()) {
        bail!("{}", tr!("Místo hry přišlo z webu MAME něco jiného. Zkus otevřít stránku té hry.", "The MAME site sent something other than the game. Try opening the page of that game."));
    }
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{set}.cast"));
    std::fs::write(&tmp, &b)?;
    Ok(std::fs::rename(&tmp, dir.join(format!("{set}.zip")))?)
}

/// Stáhne soubor z repozitáře, kde ho zveřejňuje autor.
pub fn download(hub: &Hub, r: &Requirement, p: &Progress) -> Result<PathBuf> {
    let s = r.source.as_ref().context("chybí zdroj")?;
    p.say(tr!("Stahuju {}", "Downloading {}", r.file), -1.0);
    let t = hub.tree(&s.repo, None)?;
    let b = t.files.iter().find(|b| b.path == s.path).with_context(|| tr!("V repozitáři {} už soubor {} není.", "The repository {} no longer has {}.", s.repo, s.path))?;
    hub.fetch(b, &|_| {}, p)
}

/// Uloží soubor do kořene karty pod správným názvem a ověří ho.
pub fn store(data: &Path, root: &Path, r: &Requirement, file: &Path, p: &Progress) -> Result<()> {
    let sha = git_sha_file(file)?;
    crate::plan::put_file(data, root, &r.file, file, &sha, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn finds_files_loose_and_nested() {
        let zip = |name: &str, d: &[u8]| {
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(d).unwrap();
            z.finish().unwrap().into_inner()
        };
        let req = |t: &str| -> Requirement { serde_json::from_str(&format!("{{\"folder\":\"X\",\"what\":{{\"cs\":\"\",\"en\":\"\"}},\"get\":{{\"cs\":\"\",\"en\":\"\"}},{t}}}")).unwrap() };
        let dir = std::env::temp_dir().join(format!("cardkit-supply-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pod")).unwrap();
        std::fs::write(dir.join("pod/repo.zip"), zip("repo/release/Disk.vhd.zip", &zip("Disk.vhd", b"obsah"))).unwrap();
        std::fs::write(dir.join("bios.rom"), b"kratky").unwrap();
        std::fs::write(dir.join("pod/jiny.bin"), b"12345678").unwrap();
        let p = Progress::silent();
        let all = list(&dir, &p).unwrap();
        let disk = req("\"file\":\"disk.vhd\"");
        let from = find(&all, &disk).unwrap();
        assert_eq!(std::fs::read(prepare(&from, &disk, &dir.join("tmp"), 1 << 20, &p).unwrap()).unwrap(), b"obsah");
        assert!(prepare(&from, &disk, &dir.join("tmp"), 2, &p).is_err());
        // Špatná velikost se přeskočí, správná se najde i pod jiným obvyklým názvem.
        let bios = req("\"file\":\"bios.rom\",\"size\":8,\"alias\":[\"jiny.bin\"]");
        assert!(find(&all, &bios).unwrap().ends_with("jiny.bin"));
        assert!(prepare(&dir.join("bios.rom"), &bios, &dir, 1 << 20, &p).is_err());
        assert!(find(&all, &req("\"file\":\"neni.rom\"")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
