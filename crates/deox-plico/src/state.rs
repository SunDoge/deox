//! Encode only the provided fields. Deox constructs the rest with initial()
//! and restores the patch before the very first view. No native layout access.
use crate::frame::CAPACITY;
use serde_json::Value;
use std::{fs::File, io};

pub type State = serde_json::Map<String, Value>;

fn load(source: &str) -> Result<State, String> {
    let value: Value = if source == "-" {
        serde_json::from_reader(io::stdin().lock())
    } else if let Some(path) = source.strip_prefix('@') {
        let file = File::open(path).map_err(|e| format!("cannot open state file {path}: {e}"))?;
        serde_json::from_reader(io::BufReader::new(file))
    } else {
        serde_json::from_str(source)
    }
    .map_err(|e| format!("invalid state JSON: {e}"))?;
    let Value::Object(fields) = value else {
        return Err("expected a JSON state object".into());
    };
    Ok(fields)
}

fn encode(ty: &str, value: &Value) -> Option<Vec<u8>> {
    Some(match ty {
        "bool" => vec![u8::from(value.as_bool()?)],
        "u8" => vec![value.as_u64()?.try_into().ok()?],
        "i32" => i32::try_from(value.as_i64()?).ok()?.to_le_bytes().to_vec(),
        "u32" => u32::try_from(value.as_u64()?).ok()?.to_le_bytes().to_vec(),
        "i64" => value.as_i64()?.to_le_bytes().to_vec(),
        "u64" => value.as_u64()?.to_le_bytes().to_vec(),
        "usize" => {
            let n = value.as_u64()?;
            if n > usize::MAX as u64 {
                return None;
            }
            n.to_le_bytes().to_vec()
        }
        "f32" => {
            let n = value.as_f64()? as f32;
            if !n.is_finite() {
                return None;
            }
            n.to_le_bytes().to_vec()
        }
        "f64" => value.as_f64()?.to_le_bytes().to_vec(),
        "String" => value.as_str()?.as_bytes().to_vec(),
        _ => return None,
    })
}

pub fn snapshot(keys: &[&str], mut fields: State) -> Result<Vec<u8>, String> {
    if let Some(source) = std::env::var_os("DEOX_PLICO_STATE") {
        let source = source
            .to_str()
            .ok_or("expected UTF-8 for DEOX_PLICO_STATE")?;
        fields.extend(load(source)?);
    }
    encode_patch(keys, fields)
}

fn encode_patch(keys: &[&str], mut fields: State) -> Result<Vec<u8>, String> {
    if fields.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = b"DX\x01".to_vec();
    for key in keys {
        let (name, ty) = key
            .split_once('.')
            .and_then(|(_, s)| s.split_once(':'))
            .ok_or("invalid #[persist] field name")?;
        let Some(value) = fields.remove(name) else {
            continue;
        };
        let data = encode(ty, &value)
            .ok_or_else(|| format!("invalid state field '{name}': expected {ty}"))?;
        if out.len() + 5 + key.len() + data.len() > CAPACITY - 4 {
            return Err("injected state exceeds the Plico input buffer".into());
        }
        out.push(
            key.len()
                .try_into()
                .map_err(|_| "oversized #[persist] key")?,
        );
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
    }
    if let Some(name) = fields.keys().next() {
        return Err(format!("unknown state field '{name}'"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn supplied_fields_use_wire_names_and_skip_defaults() {
        let keys = ["State.hidden:i32", "State.old:u8", "State.name:String"];
        let json = load(r#"{"name":"界","old":255}"#).unwrap();
        let mut expected =
            b"DX\x01\x0cState.old:u8\x01\0\0\0\xff\x11State.name:String\x03\0\0\0".to_vec();
        expected.extend_from_slice("界".as_bytes());
        assert_eq!(encode_patch(&keys, json).unwrap(), expected);
        assert!(encode_patch(&keys, State::new()).unwrap().is_empty());
    }

    #[test]
    fn numeric_payloads_keep_their_width_and_sign() {
        for (ty, value, bytes) in [
            ("bool", json!(true), vec![1]),
            ("u8", json!(255), vec![255]),
            ("i32", json!(i32::MIN), i32::MIN.to_le_bytes().to_vec()),
            ("u32", json!(u32::MAX), u32::MAX.to_le_bytes().to_vec()),
            ("i64", json!(i64::MIN), i64::MIN.to_le_bytes().to_vec()),
            ("u64", json!(u64::MAX), u64::MAX.to_le_bytes().to_vec()),
            ("usize", json!(42), 42_u64.to_le_bytes().to_vec()),
            ("f32", json!(-1.5), (-1.5_f32).to_le_bytes().to_vec()),
            ("f64", json!(0.25), 0.25_f64.to_le_bytes().to_vec()),
        ] {
            assert_eq!(encode(ty, &value), Some(bytes), "{ty}");
        }
    }

    #[test]
    fn rejects_malformed_objects_unknown_names_and_lossy_conversions() {
        for json in ["[]", "null", "true", "{\"x\":"] {
            assert!(load(json).is_err(), "{json}");
        }
        for (ty, value) in [
            ("bool", json!(1)),
            ("u8", json!(256)),
            ("i32", json!(2147483648_i64)),
            ("u32", json!(-1)),
            ("i64", json!(u64::MAX)),
            ("u64", json!(1.5)),
            ("usize", json!(-1)),
            ("f32", json!(1.0e100)),
            ("f64", Value::Null),
            ("String", json!([])),
        ] {
            let key = format!("State.bad:{ty}");
            let err = encode_patch(&[&key], State::from_iter([("bad".into(), value)])).unwrap_err();
            assert!(err.contains("'bad'") && err.contains(ty), "{err}");
        }
        let err = encode_patch(&["State.old:i32"], load(r#"{"new":1}"#).unwrap()).unwrap_err();
        assert!(err.contains("unknown state field 'new'"));
        let large = State::from_iter([("title".into(), json!("a".repeat(CAPACITY)))]);
        assert!(
            encode_patch(&["State.title:String"], large)
                .unwrap_err()
                .contains("buffer")
        );
    }
}
