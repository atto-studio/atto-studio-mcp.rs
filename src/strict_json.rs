//! JSON transport that rejects duplicate object keys before dispatch.
// Adapted from atto-lang/atto-index.rs src/strict_json.rs (MIT, 57019c79).
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;
impl<'de> Visitor<'de> for StrictVisitor {
    type Value = StrictValue;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without duplicate object keys")
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Bool(value)))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::from(value)))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::from(value)))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        serde_json::Number::from_f64(value)
            .map(|n| StrictValue(Value::Number(n)))
            .ok_or_else(|| E::custom("nonfinite JSON number"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value.to_owned())))
    }
    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value)))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }
    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element::<StrictValue>()? {
            values.push(value.0);
        }
        Ok(StrictValue(Value::Array(values)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON object key"));
            }
            values.insert(key, map.next_value::<StrictValue>()?.0);
        }
        Ok(StrictValue(Value::Object(values)))
    }
}

pub(crate) fn parse(input: &str) -> serde_json::Result<Value> {
    serde_json::from_str::<StrictValue>(input).map(|value| value.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicates_at_all_depths_and_after_unescaping() {
        for input in [
            r#"{"id":1,"id":2}"#,
            r#"{"params":{"arguments":{"entries":[],"entries":[]}}}"#,
            r#"{"params":{"arguments":{"entries":[],"\u0065ntries":[]}}}"#,
            r#"[{"x":1,"x":2}]"#,
            r#"{"name":"first","\u006eame":"second"}"#,
            r#"{}{}"#,
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
        for input in [
            r#"{"a":null,"b":true,"c":false,"d":-1,"e":1.5,"f":18446744073709551615,"g":["é",{"a":0}]}"#,
            r#"{"a":1,"b":{"a":2}}"#,
            r#"[{"a":1},{"a":2}]"#,
        ] {
            assert_eq!(
                parse(input).unwrap(),
                serde_json::from_str::<Value>(input).unwrap()
            );
        }
    }

    #[test]
    fn nesting_remains_bounded_by_serde_json() {
        let input = format!("{}0{}", "[".repeat(256), "]".repeat(256));
        assert!(parse(&input).is_err());
    }
}
