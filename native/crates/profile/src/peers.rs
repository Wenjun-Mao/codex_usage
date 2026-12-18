//! Fixed offline peer slots. A private adapter may supply its existing keys;
//! neither a host address nor a filesystem path is accepted as a key.
use anyhow::{Context, Result, ensure};

pub fn keys() -> Result<[String; 2]> {
    let Some(raw) = std::env::var_os("CODEX_USAGE_NATIVE_FLEET_PEERS") else {
        return Ok(["remote-a".into(), "remote-b".into()]);
    };
    parse(raw.to_str().context("non-UTF-8 fleet key")?)
}

fn parse(value: &str) -> Result<[String; 2]> {
    let (a, b) = value.split_once(',').context("expected two fleet keys")?;
    ensure!(a != b, "duplicate fleet key");
    for key in [a, b] {
        ensure!(
            (1..=32).contains(&key.len())
                && key.as_bytes()[0].is_ascii_lowercase()
                && key
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && !matches!(key, "all" | "mac" | "con" | "prn" | "aux" | "nul")
                && !(key.len() == 4
                    && (key.starts_with("com") || key.starts_with("lpt"))
                    && key.as_bytes()[3].is_ascii_digit()),
            "invalid fleet key"
        );
    }
    Ok([a.into(), b.into()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_two_distinct_local_components() -> Result<()> {
        assert_eq!(parse("station7,station8")?, ["station7", "station8"]);
        for bad in [
            "", "a", "a,a", "a,b,c", "a,", "all,b", "a,mac", "a,A", "../a,b", "a/b,x", "x,\\host",
            "x,prn", "x,lpt1", "x,con", "x,aux", "a,0", "a,b.c",
        ] {
            assert!(parse(bad).is_err());
        }
        Ok(())
    }
}
