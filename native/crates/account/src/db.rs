//! Strict borrowed access for the streaming ledger projections. The caller
//! owns the connection and transaction, including the scope of all reads.
use anyhow::{Result, ensure};
use rusqlite::{Connection, types::ValueRef};

pub struct Db<'a>(pub &'a Connection);
pub struct Row<'a>(&'a rusqlite::Row<'a>);

impl Db<'_> {
    pub fn number(&self, sql: &str) -> Result<i64> {
        let mut stmt = self.0.prepare(sql)?;
        let mut rows = stmt.query([])?;
        let value = rows
            .next()?
            .ok_or_else(|| anyhow::anyhow!("missing scalar"))?
            .get(0)?;
        ensure!(rows.next()?.is_none(), "expected one row");
        Ok(value)
    }

    pub fn each(&self, sql: &str, mut f: impl FnMut(Row<'_>) -> Result<()>) -> Result<()> {
        let mut stmt = self.0.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            f(Row(row))?;
        }
        Ok(())
    }
}

impl Row<'_> {
    pub fn int(&self, col: usize) -> Result<i64> {
        Ok(self.0.get(col)?)
    }
    pub fn optional(&self, col: usize) -> Result<Option<i64>> {
        Ok(self.0.get(col)?)
    }
    pub fn float(&self, col: usize) -> Result<f64> {
        let n: f64 = self.0.get(col)?;
        ensure!(n.is_finite(), "nonfinite");
        Ok(n)
    }
    pub fn text(&self, col: usize) -> Result<&str> {
        Ok(self.0.get_ref(col)?.as_str()?)
    }
    pub fn nullable_text(&self, col: usize) -> Result<Option<&str>> {
        Ok(self.0.get_ref(col)?.as_str_or_null()?)
    }
    pub fn blob(&self, col: usize) -> Result<Option<&[u8]>> {
        match self.0.get_ref(col)? {
            ValueRef::Null => Ok(None),
            v => Ok(Some(v.as_blob()?)),
        }
    }
}
