//! Steam's binary VDF, the layout of its own `shortcuts.vdf`: a map's items one after another, each a type byte, a
//! NUL-ended name and its value (0 a map, ended by a lone 0x08; 1 a NUL-ended UTF-8 string; 2 a little-endian i32; 3 a
//! little-endian f32), the root ended by its own 0x08. Read and written back byte for byte, the items in their order
//! (ported from the builder's `steam` crate, which wrote Steam's tiles before builder protocol 2).
//!
//! A library that doesn't read whole (a write cut short, a type this can't write back) is refused, never read
//! leniently and written back short.
use anyhow::{Result, bail};

/// The byte that ends a map.
const END: u8 = 0x08;

/// A value in a map.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Map(Map),
    Str(String),
    Int(i32),
    Float(f32),
}

/// A map: its items, named, in the file's order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Map(pub Vec<(String, Value)>);

impl Map {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn str(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Value::Str(s)) => s,
            _ => "",
        }
    }

    pub fn int(&self, key: &str) -> i32 {
        match self.get(key) {
            Some(Value::Int(n)) => *n,
            _ => 0,
        }
    }

    /// The map named `key`, added empty at the end when there is none.
    pub fn map_mut(&mut self, key: &str) -> &mut Map {
        let at = match self
            .0
            .iter()
            .position(|(k, v)| k == key && matches!(v, Value::Map(_)))
        {
            Some(i) => i,
            None => {
                self.0.push((key.to_string(), Value::Map(Map::default())));
                self.0.len() - 1
            }
        };
        match &mut self.0[at].1 {
            Value::Map(m) => m,
            _ => unreachable!("found as a map, or just added as one"),
        }
    }
}

const CUT: &str = "Steam's library stops partway through a shortcut (a write was cut short). Nothing was changed: \
                   starting Steam again usually repairs it.";

/// `bytes` read as a library's root map. No bytes: an empty map (no library yet).
pub(super) fn parse(bytes: &[u8]) -> Result<Map> {
    if bytes.is_empty() {
        return Ok(Map::default());
    }
    let mut at = 0;
    let root = body(bytes, &mut at)?;
    // Bytes past the root's end: a stray 0x08 closed it early, and the shortcuts after it would be lost.
    if at != bytes.len()
        || !root
            .0
            .iter()
            .any(|(k, v)| k == "shortcuts" && matches!(v, Value::Map(_)))
    {
        bail!(
            "Steam's library does not read as a library. Nothing was changed: starting Steam again usually repairs it."
        );
    }
    Ok(root)
}

fn body(b: &[u8], at: &mut usize) -> Result<Map> {
    let mut map = Map::default();
    loop {
        let Some(&kind) = b.get(*at) else { bail!(CUT) };
        *at += 1;
        if kind == END {
            return Ok(map);
        }
        let name = string(b, at)?;
        let value = match kind {
            0 => Value::Map(body(b, at)?),
            1 => Value::Str(string(b, at)?),
            2 => Value::Int(i32::from_le_bytes(four(b, at)?)),
            3 => Value::Float(f32::from_le_bytes(four(b, at)?)),
            other => bail!(
                "Steam's library holds a value of type {other}, which the launcher can't write back as it is: nothing \
                 was changed."
            ),
        };
        map.0.push((name, value));
    }
}

fn string(b: &[u8], at: &mut usize) -> Result<String> {
    let Some(rest) = b.get(*at..) else { bail!(CUT) };
    let Some(end) = rest.iter().position(|&c| c == 0) else {
        bail!(CUT)
    };
    let s = String::from_utf8_lossy(&rest[..end]).into_owned();
    *at += end + 1;
    Ok(s)
}

fn four(b: &[u8], at: &mut usize) -> Result<[u8; 4]> {
    let Some(v) = b.get(*at..*at + 4) else {
        bail!(CUT)
    };
    *at += 4;
    Ok(v.try_into()?)
}

/// `root` as a file's bytes.
pub(super) fn dump(root: &Map) -> Vec<u8> {
    let mut out = Vec::new();
    items(root, &mut out);
    out
}

fn items(map: &Map, out: &mut Vec<u8>) {
    for (name, value) in &map.0 {
        out.push(match value {
            Value::Map(_) => 0,
            Value::Str(_) => 1,
            Value::Int(_) => 2,
            Value::Float(_) => 3,
        });
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        match value {
            Value::Map(m) => items(m, out),
            Value::Str(s) => {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            Value::Int(n) => out.extend_from_slice(&n.to_le_bytes()),
            Value::Float(f) => out.extend_from_slice(&f.to_le_bytes()),
        }
    }
    out.push(END);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"\x00shortcuts\x00\x000\x00");
        b.extend_from_slice(b"\x02appid\x00");
        b.extend_from_slice(&(-123456789i32).to_le_bytes());
        b.extend_from_slice(b"\x01AppName\x00Emu\x00\x01Exe\x00\"/opt/emu\"\x00");
        b.extend_from_slice(b"\x03Ratio\x00");
        b.extend_from_slice(&1.5f32.to_le_bytes());
        b.extend_from_slice(b"\x00tags\x00\x010\x00favorite\x00\x08");
        b.extend_from_slice(b"\x08\x08\x08");
        b
    }

    #[test]
    fn a_library_reads_and_writes_back_byte_for_byte() -> Result<()> {
        let b = sample();
        let root = parse(&b)?;
        assert_eq!(dump(&root), b);
        let Some(Value::Map(shortcuts)) = root.get("shortcuts") else {
            panic!("{root:?}")
        };
        let Some(Value::Map(e)) = shortcuts.get("0") else {
            panic!()
        };
        assert_eq!(
            (e.int("appid"), e.str("AppName"), e.str("Exe")),
            (-123456789, "Emu", "\"/opt/emu\"")
        );
        assert_eq!(parse(&[])?, Map::default());
        Ok(())
    }

    #[test]
    fn a_library_cut_short_or_of_another_type_is_refused() {
        let b = sample();
        for len in [1, 10, b.len() - 1] {
            assert!(parse(&b[..len]).is_err(), "{len}");
        }
        let mut odd = b"\x00shortcuts\x00".to_vec();
        odd.extend_from_slice(b"\x05x\x00\x00\x08\x08");
        assert!(parse(&odd).is_err());
        assert!(parse(&[&[END][..], &b].concat()).is_err());
    }
}
