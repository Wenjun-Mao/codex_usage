use anyhow::Result;
use rusqlite::{CachedStatement, Connection};

const QUERY: &str =
    "SELECT 1 FROM speed_cache_tools WHERE file_key=?1 AND start_ms<?2 AND end_ms>?3";

pub(super) enum Tools<'a> {
    Query(&'a str, CachedStatement<'a>),
    Index(Vec<(f64, f64)>),
}

impl<'a> Tools<'a> {
    pub fn new(db: &'a Connection, key: &'a str) -> Result<Self> {
        // A normal short append should not read the source's entire tool
        // history. A large replay must not scan it once per response.
        if db
            .prepare_cached(
                "SELECT 1 FROM speed_cache_facts
            WHERE file_key=? AND dirty=1 LIMIT 1 OFFSET 63",
            )?
            .exists([key])?
        {
            let mut stmt = db.prepare_cached(
                "SELECT start_ms,end_ms FROM speed_cache_tools WHERE file_key=? ORDER BY start_ms",
            )?;
            let mut rows = stmt.query([key])?;
            let mut index = Vec::new();
            let mut latest = f64::NEG_INFINITY;
            while let Some(row) = rows.next()? {
                let end: f64 = row.get(1)?;
                if end > latest {
                    // Keep at most 16 MiB of breakpoints, then use SQL.
                    if index.len() == 1 << 20 {
                        return Ok(Self::Query(key, db.prepare_cached(QUERY)?));
                    }
                    index.push((row.get(0)?, end));
                    latest = end;
                }
            }
            return Ok(Self::Index(index));
        }
        Ok(Self::Query(key, db.prepare_cached(QUERY)?))
    }

    pub fn overlaps(&mut self, start: Option<f64>, end: Option<f64>) -> Result<bool> {
        let Some((start, end)) = start.zip(end) else {
            return Ok(false);
        };
        Ok(match self {
            Self::Query(key, q) => q.exists((*key, end, start))?,
            Self::Index(index) => {
                // For all tools starting strictly before the sample end,
                // only the latest end matters. This includes point tools.
                let n = index.partition_point(|&(a, _)| a < end);
                n > 0 && index[n - 1].1 > start
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_and_incremental_overlap_agree_on_points_boundaries_ties_and_nesting() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE speed_cache_tools(file_key TEXT,start_ms REAL,end_ms REAL);
            CREATE TABLE speed_cache_facts(file_key TEXT,dirty INTEGER);
            INSERT INTO speed_cache_tools VALUES
            ('x',10,20),('x',3,3),('x',10,14),('x',14,16),('x',17,19),('x',20,21),
            ('x',30.25,30.25),('x',30.25,35),('other',0,100);",
        )?;
        let mut query = Tools::new(&db, "x")?;
        assert!(matches!(query, Tools::Query(..)));
        db.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<64)
            INSERT INTO speed_cache_facts SELECT 'x',1 FROM n;",
        )?;
        let mut index = Tools::new(&db, "x")?;
        assert!(matches!(index, Tools::Index(_)));
        for a in 0..150 {
            for b in a..150 {
                let (start, end) = (Some(a as f64 / 4.), Some(b as f64 / 4.));
                assert_eq!(query.overlaps(start, end)?, index.overlaps(start, end)?);
            }
        }
        Ok(())
    }
}
