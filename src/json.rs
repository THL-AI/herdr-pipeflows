//! Reading JSON by the rules of FORMAT.md, and small questions about a value.

use regex_lite::Regex;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;
use std::path::Path;

/// Reads a file in which no key may stand twice in one object: programs do not agree on which of the two counts.
pub fn read(file: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read it: {e}"))?;
    parse(&text)
}

/// The same for a file that may not be there.
pub fn read_or(file: &Path, without: Value) -> Result<Value, String> {
    if !file.exists() {
        return Ok(without);
    }
    read(file).map_err(|e| format!("{}: {e}", file.display()))
}

pub fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str::<Strict>(text)
        .map(|s| s.0)
        .map_err(|e| e.to_string())
}

/// Replaces a file as a whole, so that nobody ever reads half of it.
pub fn write(file: &Path, value: &Value) -> Result<(), String> {
    let new = file.with_extension(format!("{}.new", std::process::id()));
    std::fs::create_dir_all(file.parent().unwrap_or(file))
        .and_then(|()| std::fs::write(&new, format!("{value:#}\n")))
        .and_then(|()| std::fs::rename(&new, file))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))
}

struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, x: bool) -> Result<Value, E> {
        Ok(x.into())
    }
    fn visit_i64<E>(self, x: i64) -> Result<Value, E> {
        Ok(x.into())
    }
    fn visit_u64<E>(self, x: u64) -> Result<Value, E> {
        Ok(x.into())
    }
    fn visit_f64<E>(self, x: f64) -> Result<Value, E> {
        Ok(x.into())
    }
    fn visit_str<E>(self, x: &str) -> Result<Value, E> {
        Ok(x.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(Strict(x)) = list.next_element()? {
            out.push(x);
        }
        Ok(out.into())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some((key, Strict(x))) = object.next_entry::<String, Strict>()? {
            if out.contains_key(&key) {
                let why = format!("`{key}` stands twice in the same object");
                return Err(A::Error::custom(why));
            }
            out.insert(key, x);
        }
        Ok(out.into())
    }
}

/// The text of a field, or "" when it is not there or no text.
pub fn text<'a>(object: &'a Value, key: &str) -> &'a str {
    object[key].as_str().unwrap_or("")
}

/// The list in a field, or an empty one.
pub fn list<'a>(object: &'a Value, key: &str) -> &'a [Value] {
    object[key].as_array().map_or(&[], Vec::as_slice)
}

/// The texts of the list in a field.
pub fn texts<'a>(object: &'a Value, key: &str) -> Vec<&'a str> {
    list(object, key).iter().filter_map(Value::as_str).collect()
}

/// The object in a field as pairs, in the order of the file.
pub fn pairs<'a>(object: &'a Value, key: &str) -> Vec<(&'a str, &'a Value)> {
    let map = object[key].as_object();
    map.into_iter()
        .flatten()
        .map(|(k, v)| (k.as_str(), v))
        .collect()
}

pub fn has(object: &Value, key: &str) -> bool {
    object.get(key).is_some()
}

/// Whether the whole text is as the pattern says.
pub fn fits(text: &str, pattern: &str) -> bool {
    let whole = Regex::new(&format!("^(?:{pattern})$")).expect("our own pattern");
    whole.is_match(text)
}

pub fn is_name(x: &Value) -> bool {
    x.as_str().is_some_and(name_fits)
}

pub fn name_fits(x: &str) -> bool {
    fits(x, "[a-z][a-z0-9-]{0,39}")
}

pub fn is_text(x: &Value) -> bool {
    x.as_str().is_some_and(|x| !x.trim().is_empty())
}

/// What the panel shows as a title: a text of at most 24 characters.
pub fn is_title(x: &Value) -> bool {
    is_text(x) && x.as_str().is_some_and(|x| x.chars().count() <= 24)
}

/// The fields of an object that are not among the allowed ones.
pub fn unknown<'a>(object: &'a Value, allowed: &[&str]) -> Vec<&'a str> {
    let keys = object.as_object().into_iter().flat_map(Map::keys);
    keys.map(String::as_str)
        .filter(|k| !allowed.contains(k))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_twice_is_a_mistake() {
        let bad = parse(r#"[{"a": {"b": 1, "c": 2, "b": 1}}]"#).unwrap_err();
        assert!(bad.contains("`b` stands twice"), "{bad}");
        let good = r#"{"z":[{"b":1},{"b":-2.5}],"a":{"b":null,"c":[true,"x"]}}"#;
        assert_eq!(parse(good).unwrap().to_string(), good);
    }
}
