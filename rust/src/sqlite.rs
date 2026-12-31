//! Minimal read-only SQLite reader: enough to scan the bot's tables without a database library.
use crate::Res;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Val { Null, Int(i64), Real(f64), Text(String), Blob }

impl Val {
    pub fn text(&self) -> &str { if let Val::Text(s) = self { s } else { "" } }
    pub fn num(&self) -> Option<f64> {
        match self {
            Val::Int(i) => Some(*i as f64),
            Val::Real(r) => Some(*r),
            Val::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}
pub type Row = BTreeMap<String, Val>;

pub struct Db { b: Vec<u8>, page: usize, usable: usize }

fn be(b: &[u8]) -> usize { b.iter().fold(0, |a, x| a << 8 | *x as usize) }

/// Returns the value and the number of bytes used.
fn varint(b: &[u8]) -> Res<(i64, usize)> {
    let mut v: u64 = 0;
    for i in 0..9 {
        let x = *b.get(i).ok_or("database: truncated number")?;
        if i == 8 { return Ok(((v << 8 | x as u64) as i64, 9)); }
        v = v << 7 | (x & 0x7f) as u64;
        if x < 0x80 { return Ok((v as i64, i + 1)); }
    }
    unreachable!()
}

impl Db {
    pub fn open(path: &Path) -> Res<Db> {
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        // Recent writes may live only in the -wal file; reading without it would silently miss trades.
        if std::fs::metadata(&wal).is_ok_and(|m| m.len() > 0) {
            return Err("the trade database is in use. Stop the bot, then run this again.".into());
        }
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if b.len() < 512 || &b[..16] != b"SQLite format 3\0" { return Err(format!("{} is not a SQLite database", path.display())); }
        let page = match be(&b[16..18]) { 1 => 65536, p => p };
        if page < 512 || !page.is_power_of_two() || be(&b[56..60]) > 1 { return Err("database: unsupported format".into()); }
        let usable = page - b[20] as usize;
        Ok(Db { b, page, usable })
    }

    fn page(&self, n: usize) -> Res<&[u8]> {
        n.checked_sub(1).and_then(|i| self.b.get(i * self.page..(i + 1) * self.page)).ok_or(format!("database: page {n} is missing"))
    }

    fn payload(&self, p: &[u8], at: usize, total: usize) -> Res<Vec<u8>> {
        let u = self.usable;
        let max = u - 35;
        let local = if total <= max { total } else {
            let m = (u - 12) * 32 / 255 - 23;
            let k = m + (total - m) % (u - 4);
            if k <= max { k } else { m }
        };
        let mut out = p.get(at..at + local).ok_or("database: damaged record")?.to_vec();
        if local < total {
            let mut next = be(p.get(at + local..at + local + 4).ok_or("database: damaged record")?);
            while out.len() < total {
                let o = self.page(next)?;
                let n = (total - out.len()).min(u - 4);
                out.extend_from_slice(&o[4..4 + n]);
                next = be(&o[..4]);
            }
        }
        Ok(out)
    }

    fn walk(&self, n: usize, depth: usize, out: &mut Vec<(i64, Vec<Val>)>) -> Res<()> {
        if depth > 20 { return Err("database: damaged tree".into()); }
        let p = self.page(n)?;
        let h = if n == 1 { 100 } else { 0 };
        let cells = be(&p[h + 3..h + 5]);
        let (kind, head) = (p[h], if p[h] == 5 { 12 } else { 8 });
        for i in 0..cells {
            let c = h + head + 2 * i;
            let at = be(p.get(c..c + 2).ok_or("database: damaged page")?);
            let cell = p.get(at..).ok_or("database: damaged page")?;
            match kind {
                5 => self.walk(be(cell.get(..4).ok_or("database: damaged page")?), depth + 1, out)?,
                13 => {
                    let (len, a) = varint(cell)?;
                    let (id, b) = varint(&cell[a..])?;
                    if len < 0 || len as usize > self.b.len() { return Err("database: damaged record".into()); }
                    out.push((id, record(&self.payload(p, at + a + b, len as usize)?)?));
                }
                _ => return Err("database: unexpected page type".into()),
            }
        }
        if kind == 5 { self.walk(be(&p[h + 8..h + 12]), depth + 1, out)?; }
        Ok(())
    }

    /// All rows of a table, by column name.
    pub fn table(&self, name: &str) -> Res<Vec<Row>> {
        let mut schema = vec![];
        self.walk(1, 0, &mut schema)?;
        let t = schema.iter().find(|r| r.1.len() >= 5 && r.1[0].text() == "table" && r.1[1].text() == name).ok_or(format!("database has no table '{name}'"))?;
        let sql = t.1[4].text();
        let body = sql.split_once('(').and_then(|x| x.1.rsplit_once(')')).ok_or("database: unreadable table definition")?.0;
        let cols: Vec<(String, bool)> = body.split(',').map(|c| (c.split_whitespace().next().unwrap_or("").to_string(), c.to_uppercase().contains("INTEGER PRIMARY KEY"))).collect();
        let mut rows = vec![];
        self.walk(t.1[3].num().unwrap_or(0.0) as usize, 0, &mut rows)?;
        Ok(rows.into_iter().map(|(id, v)| {
            let mut v = v.into_iter();
            cols.iter().map(|(c, key)| {
                let x = v.next().unwrap_or(Val::Null);
                (c.clone(), if *key { Val::Int(id) } else { x })
            }).collect()
        }).collect())
    }
}

fn record(b: &[u8]) -> Res<Vec<Val>> {
    let (hlen, mut i) = varint(b)?;
    let mut at = hlen as usize;
    let mut out = vec![];
    while i < hlen as usize {
        let (t, n) = varint(&b[i..])?;
        i += n;
        let len = match t { 0 | 8 | 9 => 0, 1..=4 => t as usize, 5 => 6, 6 | 7 => 8, t if t >= 12 => (t as usize - 12) / 2, _ => return Err("database: bad type".into()) };
        let d = b.get(at..at + len).ok_or("database: damaged record")?;
        at += len;
        out.push(match t {
            0 => Val::Null,
            8 => Val::Int(0),
            9 => Val::Int(1),
            1..=6 => Val::Int(d.iter().skip(1).fold(d[0] as i8 as i64, |a, x| a << 8 | *x as i64)),
            7 => Val::Real(f64::from_be_bytes(d.try_into().unwrap())),
            t if t % 2 == 1 => Val::Text(String::from_utf8_lossy(d).into_owned()),
            _ => Val::Blob,
        });
    }
    Ok(out)
}
