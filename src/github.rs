//! Čtení repozitářů z GitHubu bez přihlášení. Každý stažený soubor se ověřuje proti otisku z gitu.
use crate::{tr, Progress};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const AGENT: &str = "SiDi-CardKit";
const MAX_FILE: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq)]
pub struct Blob {
    pub repo: String,
    pub commit: String,
    pub path: String,
    pub sha: String,
    pub size: u64,
}

impl Blob {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
    pub fn ext(&self) -> String {
        ext_of(self.file_name())
    }
}

pub fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

#[derive(Clone)]
pub struct Tree {
    pub commit: String,
    pub files: Vec<Blob>,
    /// Vyplněno, když se nepovedlo spojit a použila se poslední uložená podoba.
    pub offline: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Head {
    commit: String,
}

#[derive(Deserialize)]
struct RawTree {
    tree: Vec<RawEntry>,
    #[serde(default)]
    truncated: bool,
}
#[derive(Deserialize)]
struct RawEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    sha: String,
    #[serde(default)]
    size: u64,
}

pub struct Hub {
    agent: ureq::Agent,
    cache: PathBuf,
}

/// Otisk, jaký souboru dává git.
pub fn git_sha(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", data.len()));
    h.update(data);
    hex(&h.finalize())
}

/// Otisk souboru na disku bez načtení celého do paměti.
pub fn git_sha_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", f.metadata()?.len()));
    let mut buf = vec![0u8; 1 << 18];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn url_path(p: &str) -> String {
    let mut s = String::new();
    for b in p.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

impl Hub {
    pub fn new(data: &Path) -> Result<Hub> {
        let tls = native_tls::TlsConnector::new().with_context(|| tr!("Nejde připravit šifrované spojení", "Cannot set up a secure connection"))?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .https_only(true)
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .user_agent(AGENT)
            .build();
        let cache = data.join("cache");
        std::fs::create_dir_all(cache.join("soubory"))?;
        std::fs::create_dir_all(cache.join("repozitare"))?;
        Ok(Hub { agent, cache })
    }

    /// Poslední verze repozitáře. Čte se stejně jako při git fetch, tahle cesta nečerpá
    /// hodinový limit rozhraní API. To se použije, jen když odpověď nejde přečíst.
    fn head(&self, repo: &str, branch: &str) -> Result<Head> {
        let url = format!("https://github.com/{repo}.git/info/refs?service=git-upload-pack");
        let refs = self.agent.get(&url).call().ok().and_then(|r| {
            let mut b = Vec::new();
            r.into_reader().take(50 << 20).read_to_end(&mut b).ok()?;
            Some(b)
        });
        if let Some(commit) = refs.and_then(|b| commit_of(&b, branch)) {
            return Ok(Head { commit });
        }
        let url = format!("https://api.github.com/repos/{repo}/commits/{branch}");
        let r = self.agent.get(&url).set("Accept", "application/vnd.github.sha").call().map_err(|e| api_error(repo, e))?;
        let commit = r.into_string()?.trim().to_string();
        if !is_sha(&commit) {
            bail!("{}", tr!("GitHub vrátil nečekanou odpověď pro {repo}", "GitHub returned an unexpected answer for {repo}"));
        }
        Ok(Head { commit })
    }

    /// Seznam souborů v nejnovější podobě repozitáře.
    pub fn tree(&self, repo: &str, branch: Option<&str>) -> Result<Tree> {
        let branch = branch.unwrap_or("HEAD");
        let key = format!("{repo}@{branch}").replace(['/', '\\', ':'], "_");
        let head_file = self.cache.join("repozitare").join(format!("{key}.json"));
        let load = |commit: &str| -> Option<Vec<u8>> {
            std::fs::read(self.cache.join("repozitare").join(format!("{key}.{commit}.strom"))).ok()
        };
        let res = (|| -> Result<(Head, Vec<u8>)> {
            let head = self.head(repo, branch)?;
            if let Some(b) = load(&head.commit) {
                return Ok((head, b));
            }
            let url = format!("https://api.github.com/repos/{repo}/git/trees/{}?recursive=1", head.commit);
            let mut body = Vec::new();
            self.agent.get(&url).call().map_err(|e| api_error(repo, e))?
                .into_reader().take(200 << 20).read_to_end(&mut body)?;
            Ok((head, body))
        })();
        let (head, body, offline) = match res {
            Ok((h, b)) => (h, b, None),
            Err(e) => {
                let old: Option<Head> = std::fs::read(&head_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
                match old.and_then(|h| load(&h.commit).map(|b| (h, b))) {
                    Some((h, b)) => (h, b, Some(e.to_string())),
                    None => return Err(e),
                }
            }
        };
        let raw: RawTree = serde_json::from_slice(&body).with_context(|| tr!("Nečitelný obsah repozitáře {repo}", "Unreadable contents of repository {repo}"))?;
        if raw.truncated {
            bail!("{}", tr!("Repozitář {repo} je příliš velký, GitHub vrátil jen část seznamu", "Repository {repo} is too large, GitHub returned only part of the list"));
        }
        if offline.is_none() {
            // Starší podoby téhož repozitáře už nejsou potřeba.
            for e in std::fs::read_dir(self.cache.join("repozitare"))?.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with(&format!("{key}.")) && n.ends_with(".strom") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
            std::fs::write(self.cache.join("repozitare").join(format!("{key}.{}.strom", head.commit)), &body)?;
            std::fs::write(&head_file, serde_json::to_vec(&head)?)?;
        }
        let files = raw.tree.into_iter().filter(|e| e.kind == "blob" && safe_repo_path(&e.path)).map(|e| Blob {
            repo: repo.to_string(),
            commit: head.commit.clone(),
            path: e.path,
            sha: e.sha,
            size: e.size,
        }).collect();
        Ok(Tree { commit: head.commit, files, offline })
    }

    fn blob_file(&self, sha: &str) -> PathBuf {
        self.cache.join("soubory").join(&sha[..2]).join(sha)
    }

    /// Vrátí cestu ke staženému souboru v mezipaměti.
    pub fn fetch(&self, b: &Blob, on_bytes: &(dyn Fn(u64) + Sync), p: &Progress) -> Result<PathBuf> {
        let file = self.blob_file(&b.sha);
        if file.metadata().map(|m| m.len() == b.size).unwrap_or(false) && git_sha_file(&file)? == b.sha {
            on_bytes(b.size);
            return Ok(file);
        }
        if b.size > MAX_FILE {
            bail!("{}", tr!("{} je nečekaně velký", "{} is unexpectedly large", b.path));
        }
        std::fs::create_dir_all(file.parent().unwrap())?;
        let url = format!("https://raw.githubusercontent.com/{}/{}/{}", b.repo, b.commit, url_path(&b.path));
        let mut last = None;
        for attempt in 0..3 {
            p.check()?;
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(800 * attempt));
            }
            match self.download(&url, b, &file, p) {
                Ok(()) => {
                    on_bytes(b.size);
                    return Ok(file);
                }
                Err(e) => last = Some(e),
            }
        }
        p.check()?;
        Err(last.unwrap()).with_context(|| tr!("Nejde stáhnout {}", "Cannot download {}", b.path))
    }

    fn download(&self, url: &str, b: &Blob, file: &Path, p: &Progress) -> Result<()> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let tmp = file.with_extension(format!("cast{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let res = (|| -> Result<()> {
            let mut rd = self.agent.get(url).call()?.into_reader().take(b.size + 1);
            let mut out = std::fs::File::create(&tmp)?;
            let mut buf = vec![0u8; 1 << 16];
            loop {
                p.check()?;
                let n = rd.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut out, &buf[..n])?;
            }
            drop(out);
            if git_sha_file(&tmp)? != b.sha {
                bail!("{}", tr!("kontrolní součet nesouhlasí", "checksum mismatch"));
            }
            std::fs::rename(&tmp, file)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res
    }

    /// Stáhne víc souborů najednou. Výsledky jsou ve stejném pořadí jako vstup.
    pub fn fetch_all(&self, blobs: &[Blob], label: &str, p: &Progress) -> Vec<Result<PathBuf>> {
        let total: u64 = blobs.iter().map(|b| b.size).sum::<u64>().max(1);
        let done = AtomicU64::new(0);
        let count = AtomicUsize::new(0);
        let next = AtomicUsize::new(0);
        let out: Mutex<Vec<Option<Result<PathBuf>>>> = Mutex::new(blobs.iter().map(|_| None).collect());
        std::thread::scope(|s| {
            for _ in 0..8.min(blobs.len()) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(b) = blobs.get(i) else { break };
                    let r = self.fetch(b, &|n| { done.fetch_add(n, Ordering::Relaxed); }, p);
                    let c = count.fetch_add(1, Ordering::Relaxed) + 1;
                    let d = done.load(Ordering::Relaxed);
                    p.say(tr!("{label}: {c} z {} ({})", "{label}: {c} of {} ({})", blobs.len(), crate::human_size(d)), d as f32 / total as f32);
                    out.lock().unwrap()[i] = Some(r);
                });
            }
        });
        out.into_inner().unwrap().into_iter().map(|r| r.unwrap()).collect()
    }

    pub fn unpack_dir(&self, sha: &str) -> PathBuf {
        self.cache.join("rozbalene").join(sha)
    }
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Najde v odpovědi gitu verzi větve. Řádek má tvar: 4 znaky délky, otisk, mezera, název.
fn commit_of(body: &[u8], branch: &str) -> Option<String> {
    let names = [branch.to_string(), format!("refs/heads/{branch}"), format!("refs/tags/{branch}")];
    let (mut rest, mut found) = (body, [None, None, None]);
    while rest.len() >= 4 {
        let n = usize::from_str_radix(std::str::from_utf8(&rest[..4]).ok()?, 16).ok()?;
        if n < 4 {
            rest = &rest[4..];
            continue;
        }
        let line = String::from_utf8_lossy(rest.get(4..n)?).to_string();
        rest = &rest[n..];
        let Some((sha, name)) = line.split_once(' ') else { continue };
        let name = name.split('\0').next().unwrap_or("").trim_end();
        if let Some(k) = names.iter().position(|x| x == name).filter(|_| is_sha(sha)) {
            found[k] = Some(sha.to_string());
        }
    }
    found.into_iter().flatten().next()
}

fn api_error(repo: &str, e: ureq::Error) -> anyhow::Error {
    anyhow::anyhow!(match e {
        ureq::Error::Status(403 | 429, r) => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let wait = r.header("x-ratelimit-reset").and_then(|t| t.parse::<u64>().ok()).map_or(60, |t| t.saturating_sub(now) / 60 + 1).min(60);
            tr!("GitHub na chvíli omezil počet dotazů, zkus to za {wait} min", "GitHub is limiting requests for a while, try again in {wait} min")
        }
        ureq::Error::Status(404, _) => tr!("Repozitář {repo} na GitHubu neexistuje", "Repository {repo} does not exist on GitHub"),
        e => tr!("GitHub neodpovídá: {e}", "GitHub is not responding: {e}"),
    })
}

/// Cesty z repozitáře se používají jako názvy souborů, proto nesmějí vést jinam.
fn safe_repo_path(p: &str) -> bool {
    !p.is_empty() && !p.contains(['\\', ':', '\0']) && p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha_matches_git() {
        assert_eq!(git_sha(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
    }
    #[test]
    fn git_refs() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let line = |t: String| format!("{:04x}{t}", t.len() + 4);
        let body = [line("# service=git-upload-pack\n".into()), "0000".into(), line(format!("{a} HEAD\0multi_ack symref=HEAD:refs/heads/master\n")), line(format!("{b} refs/heads/vyvoj\n")), "0000".into()].concat();
        assert_eq!(commit_of(body.as_bytes(), "HEAD"), Some(a));
        assert_eq!(commit_of(body.as_bytes(), "vyvoj"), Some(b));
        assert_eq!(commit_of(body.as_bytes(), "jina"), None);
        assert_eq!(commit_of(b"<html>chyba</html>", "HEAD"), None);
    }
    #[test]
    fn paths() {
        assert_eq!(url_path("a b/ř&.mra"), "a%20b/%C5%99%26.mra");
        assert!(!safe_repo_path("a/../b"));
        assert!(!safe_repo_path("C:/x"));
        assert!(safe_repo_path("Cores/menu/x.rbf"));
    }
}
