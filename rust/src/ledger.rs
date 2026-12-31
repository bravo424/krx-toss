//! Record of every idea ever tested. The more ideas tried, the higher the bar for the next one,
//! so agents must not be able to forget their failures. Append-only.
use crate::Res;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Ledger { path: PathBuf, trials: BTreeMap<String, f64>, passed: Vec<String>, spent: Vec<String>, approved: Vec<String>, values: BTreeMap<(String, String), f64>, /// (day, kind, id), in order.
    pub log: Vec<(u32, String, String)> }

impl Ledger {
    pub fn open(dir: &Path) -> Res<Ledger> {
        let mut l = Ledger { path: dir.join("ledger.csv"), trials: BTreeMap::new(), passed: vec![], spent: vec![], approved: vec![], values: BTreeMap::new(), log: vec![] };
        let text = match std::fs::read_to_string(&l.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("ledger: {e}")),
        };
        for r in text.lines() {
            let c: Vec<&str> = r.split(',').collect();
            if c.len() != 4 { return Err(format!("ledger row is damaged: '{r}'")); }
            l.log.push((c[0].parse().unwrap_or(0), c[1].into(), c[2].into()));
            l.note(c[1], c[2], c[3].parse().map_err(|_| format!("ledger row is damaged: '{r}'"))?);
        }
        Ok(l)
    }
    fn note(&mut self, kind: &str, id: &str, sr: f64) {
        match kind {
            "trial" => { self.trials.insert(id.into(), sr); }
            "pass" => self.passed.push(id.into()),
            "holdout" => self.spent.push(id.into()),
            "approved" => self.approved.push(id.into()),
            _ => { self.values.insert((kind.into(), id.into()), sr); }
        }
    }
    pub fn add(&mut self, kind: &str, rows: &[(String, f64)]) -> Res<()> {
        if let Some(d) = self.path.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).map_err(|e| e.to_string())?;
        for (id, sr) in rows {
            let id = id.replace(',', ";");
            writeln!(f, "{},{kind},{id},{sr}", crate::date::today_kst()).map_err(|e| e.to_string())?;
            self.note(kind, &id, *sr);
        }
        Ok(())
    }
    /// Distinct ideas tested so far. Re-running the same idea does not count twice.
    pub fn count(&self) -> usize { self.trials.len() }
    pub fn variance(&self) -> f64 { crate::stats::sd(&self.trials.values().copied().collect::<Vec<_>>()).powi(2) }
    pub fn passed(&self, id: &str) -> bool { self.passed.iter().any(|x| x == id) }
    pub fn value(&self, kind: &str, id: &str) -> Option<f64> { self.values.get(&(kind.into(), id.into())).copied() }
    /// Survived the one-time test on unseen data.
    pub fn approved(&self, id: &str) -> bool { self.approved.iter().any(|x| x == id) }
    pub fn holdout_spent(&self, id: &str) -> bool { self.spent.iter().any(|x| x == id) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remembers_across_runs() {
        let dir = std::env::temp_dir().join(format!("sra-ledger-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut l = Ledger::open(&dir).unwrap();
        l.add("trial", &[("a".into(), 0.1), ("b".into(), -0.1)]).unwrap();
        l.add("trial", &[("a".into(), 0.1)]).unwrap();
        l.add("holdout", &[("a".into(), 0.0)]).unwrap();
        let l = Ledger::open(&dir).unwrap();
        assert_eq!(l.count(), 2);
        assert!(l.holdout_spent("a") && !l.holdout_spent("b"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
