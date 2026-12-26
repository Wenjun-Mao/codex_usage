//! Version 1 is positional. Use exact tuple lengths and integer types, not
//! SQLite affinity or JSON floats, for foreign keys and counters.
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize, de};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{self, Write};

pub(crate) mod opening;

// Serde also accepts positional struct arrays. Only event tuples are
// positional; a sixth array slot must not become a second audio wire format.
pub(crate) fn object<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a fleet object")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(de::value::MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Object(std::marker::PhantomData))
}

// serde's ordinary map decoder silently keeps the last duplicate. Never
// let that choose between two usage counts or backfill receipts.
pub(crate) fn unique<'de, D, T>(input: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Fields<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with unique keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut fields: A,
        ) -> Result<Self::Value, A::Error> {
            let mut values = BTreeMap::new();
            while let Some((key, value)) = fields.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate field"));
                }
            }
            Ok(values)
        }
    }
    input.deserialize_map(Fields(std::marker::PhantomData))
}

pub(crate) fn opaque(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        hex::encode(Sha256::digest(s.as_bytes()))
    }
}

pub(crate) fn project_key(s: &str) -> String {
    format!("remote-project:{}", opaque(s))
}

pub(crate) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn label(s: &str) -> String {
    let leaf = s
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    if leaf.is_empty() || leaf.contains([':', '@']) || leaf.chars().any(char::is_control) {
        "Unknown project".into()
    } else {
        leaf.chars().take(160).collect()
    }
}

// Python's nested JSON fields are themselves strings in the wire protocol.
// Match ensure_ascii (including surrogate pairs), and its two separator modes.
pub(crate) struct Ascii(pub bool);
impl serde_json::ser::Formatter for Ascii {
    fn write_string_fragment<W: Write + ?Sized>(&mut self, w: &mut W, s: &str) -> io::Result<()> {
        if s.bytes().all(|b| b < 127) {
            return w.write_all(s.as_bytes());
        }
        for c in s.encode_utf16() {
            if c < 127 {
                w.write_all(&[c as u8])?
            } else {
                write!(w, "\\u{c:04x}")?
            }
        }
        Ok(())
    }
    fn begin_array_value<W: Write + ?Sized>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(if self.0 { b", " } else { b"," })
        }
    }
    fn begin_object_key<W: Write + ?Sized>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.begin_array_value(w, first)
    }
    fn begin_object_value<W: Write + ?Sized>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(if self.0 { b": " } else { b":" })
    }
}

pub(crate) fn encode(value: &impl Serialize, spaces: bool) -> Result<String> {
    let mut bytes = vec![];
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut bytes,
        Ascii(spaces),
    ))?;
    Ok(String::from_utf8(bytes)?)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Export {
    pub version: u32,
    pub revision: i64,
    pub capture: Option<(String, String)>,
    #[serde(deserialize_with = "object")]
    pub image: ImageState,
    #[serde(deserialize_with = "opening::peer_tables")]
    pub tables: Tables,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::audio::present"
    )]
    pub audio: Option<crate::audio::Audio>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImageState {
    pub status: String,
    pub artifacts_total: i64,
    pub tasks_total: i64,
    pub completed: Vec<usize>,
    #[serde(deserialize_with = "unique")]
    pub unavailable: BTreeMap<String, bool>,
}

impl ImageState {
    pub fn read(db: &Connection) -> Result<Self> {
        let raw:String=db.query_row("select coalesce((select value from ledger_meta where key='image_backfill_state_v1'),'{}')",[],|r|r.get(0))?;
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct State {
            status: Option<String>,
            artifacts_total: i64,
            tasks_total: i64,
            completed: Vec<Value>,
            #[serde(deserialize_with = "unique")]
            unavailable: BTreeMap<String, Value>,
        }
        let state: State = serde_json::from_str(&raw)?;
        let result = Self {
            status: state.status.unwrap_or_else(|| "pending".into()),
            artifacts_total: state.artifacts_total,
            tasks_total: state.tasks_total,
            completed: (0..state.completed.len()).collect(),
            unavailable: (0..state.unavailable.len())
                .map(|i| (i.to_string(), true))
                .collect(),
        };
        result.check()?;
        Ok(result)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            matches!(self.status.as_str(), "complete" | "pending" | "partial")
                && self.artifacts_total >= 0
                && self.tasks_total >= 0
                && self.completed.iter().copied().eq(0..self.completed.len())
                && (0..self.unavailable.len())
                    .all(|i| self.unavailable.get(&i.to_string()) == Some(&true)),
            "invalid image counters"
        );
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn combine(&mut self, next: Self) -> Result<()> {
        if self.status != "complete" || next.status != "complete" {
            self.status = "pending".into();
        }
        self.tasks_total = self
            .tasks_total
            .checked_add(next.tasks_total)
            .ok_or_else(|| anyhow::anyhow!("task overflow"))?;
        self.artifacts_total = self
            .artifacts_total
            .checked_add(next.artifacts_total)
            .ok_or_else(|| anyhow::anyhow!("artifact overflow"))?;
        for _ in next.completed {
            self.completed.push(self.completed.len());
        }
        for _ in next.unavailable {
            self.unavailable
                .insert(self.unavailable.len().to_string(), true);
        }
        Ok(())
    }
}

type S = String;
type I = i64;

macro_rules! rows {
    ($($name:ident ($($idx:literal:$ty:ty),+)),+ $(,)?) => {
        $(
            #[derive(Serialize,Deserialize)]
            pub(crate) struct $name($(pub $ty),+);
            impl $name{
                pub fn select(db:&Connection,sql:&str)->Result<Vec<Self>>{
                    let mut stmt=db.prepare(sql)?;
                    let rows=stmt.query_map([],|r|Ok(Self($(r.get::<_,$ty>($idx)?),+)))?;
                    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
                }
            }
        )+
    }
}
rows! {
    Source(0:I,1:S,2:I,3:S,4:I,5:I),
    Generation(0:I,1:I,2:S,3:I,4:I,5:S,6:Option<S>),
    Project(0:I,1:S,2:S,3:S,4:bool),
    Model(0:I,1:S),
    Task(0:S,1:S,2:S,3:Option<I>,4:S,5:S),
    Context(0:I,1:I,2:S,3:S,4:S,5:bool),
    Usage(0:I,1:I,2:S,3:I,4:S,5:S,6:I,7:I,8:S,9:S,10:I,11:I,12:I,13:I,14:I,15:I),
    Image(0:I,1:S,2:S,3:I,4:S,5:S,6:S,7:S,8:I,9:S,10:S,11:I,12:Option<I>,13:Option<I>,14:S,15:S,16:S,17:S,18:S,19:S,20:S),
    AudioEvent(0:I,1:S,2:S,3:S,4:I,5:I,6:S,7:S,8:Option<I>,9:Option<I>,10:Option<I>,11:I),
    Speed(0:I,1:I,2:S,3:I,4:S,5:S,6:S),
    SpeedIdentity(0:S,1:I,2:I,3:I),
    Recovery(0:I,1:I,2:S,3:S,4:I),
    Transition(0:S,1:S,2:S,3:S,4:S,5:S,6:I,7:S),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tables {
    pub source: Vec<Source>,
    pub generation: Vec<Generation>,
    pub project: Vec<Project>,
    pub model: Vec<Model>,
    pub task: Vec<Task>,
    pub context: Vec<Context>,
    pub usage: Vec<Usage>,
    pub image: Vec<Image>,
    pub speed: Vec<Speed>,
    pub speed_identity: Vec<SpeedIdentity>,
    pub speed_recovery: Vec<Recovery>,
    pub transition: Vec<Transition>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "opening::present"
    )]
    pub opening_gap_generations_v1: Vec<i64>,
}
