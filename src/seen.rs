//! Pamatuje si, která jádra už repozitář nabízel, aby šlo označit ta, která přibyla.
use crate::catalog::Catalog;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

type Store = BTreeMap<String, BTreeSet<String>>;

pub struct Seen {
    file: PathBuf,
    /// Stav při spuštění aplikace. Neměnný, aby štítky po opakovaném načtení nezmizely.
    before: Store,
}

impl Seen {
    pub fn open(data: &Path) -> Self {
        let file = data.join("seen.json");
        let before = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Seen { file, before }
    }

    /// Vrátí jádra, která od minula přibyla, a zapamatuje si současný stav.
    pub fn update(&self, cat: &Catalog) -> HashSet<usize> {
        let ids: Vec<&str> = cat.cores.iter().map(|c| c.id.as_str()).collect();
        self.apply(cat.board.name(), &ids, cat.complete)
    }

    fn apply(&self, board: &str, ids: &[&str], complete: bool) -> HashSet<usize> {
        let old = self.before.get(board);
        // Neúplný první seznam by příště označil jako nové všechno, co v něm chybělo.
        if old.is_some() || complete {
            let mut all: Store = std::fs::read(&self.file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            all.entry(board.to_string()).or_default().extend(ids.iter().map(|s| s.to_string()));
            let tmp = self.file.with_extension("tmp");
            if let Ok(b) = serde_json::to_vec(&all) {
                let _ = self.file.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, &self.file));
            }
        }
        old.map(|o| ids.iter().enumerate().filter(|(_, i)| !o.contains(**i)).map(|x| x.0).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marks_only_added() {
        let d = std::env::temp_dir().join(format!("cardkit-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // Neúplné první načtení se nepamatuje, úplné nic neoznačí.
        assert!(Seen::open(&d).apply("SiDi", &["a"], false).is_empty());
        assert!(Seen::open(&d).apply("SiDi", &["a", "b"], true).is_empty());
        let s = Seen::open(&d);
        assert_eq!(s.apply("SiDi", &["a", "b", "c"], true), HashSet::from([2]));
        assert_eq!(s.apply("SiDi", &["a", "b", "c"], true), HashSet::from([2]), "štítek vydrží do zavření");
        assert!(s.apply("SiDi128", &["x"], true).is_empty(), "každá deska zvlášť");
        // Výpadek zdroje nic nezapomene.
        Seen::open(&d).apply("SiDi", &["a"], false);
        assert!(Seen::open(&d).apply("SiDi", &["a", "b", "c"], true).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
