use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserializer;
use serde_json::{Map, Value};
use std::fmt;

/// 只构建统计需要的 JSON 字段。跳过的内容仍由 Serde 校验 JSON 结构。
#[derive(Clone, Copy)]
pub(super) enum LogJson {
    Value,
    Object(&'static [(&'static str, Self)]),
    Array(&'static Self),
}

impl LogJson {
    pub(super) fn parse(self, line: &str) -> serde_json::Result<Value> {
        let mut json = serde_json::Deserializer::from_str(line);
        let value = self.deserialize(&mut json)?;
        json.end()?;
        Ok(value)
    }
}

impl<'de> DeserializeSeed<'de> for LogJson {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, json: D) -> Result<Value, D::Error> {
        match self {
            Self::Value => serde::Deserialize::deserialize(json),
            _ => json.deserialize_any(self),
        }
    }
}

impl<'de> Visitor<'de> for LogJson {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON 日志值")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut kept = Map::new();
        if let Self::Object(fields) = self {
            while let Some(key) = map.next_key::<String>()? {
                if let Some(&(_, projection)) = fields.iter().find(|(name, _)| *name == key) {
                    kept.insert(key, map.next_value_seed(projection)?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        } else {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        }
        Ok(Value::Object(kept))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut kept = Vec::new();
        if let Self::Array(item) = self {
            while let Some(value) = seq.next_element_seed(*item)? {
                kept.push(value);
            }
        } else {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
        }
        Ok(Value::Array(kept))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }
}

#[cfg(test)]
mod tests {
    use super::LogJson::{Array, Object, Value};
    use serde_json::json;

    #[test]
    fn verify_projection_keeps_value_shapes_and_validates_skipped_structure() {
        const RECORD: super::LogJson = Object(&[("message", Array(&Object(&[("text", Value)])))]);
        assert_eq!(
            RECORD
                .parse(r#"{"message":[{"text":"旧","text":"新","output":{"raw":[1,2]}}]}"#)
                .unwrap(),
            json!({"message":[{"text":"新"}]})
        );
        assert_eq!(
            RECORD.parse(r#"{"message":"纯文本"}"#).unwrap(),
            json!({"message":"纯文本"})
        );
        assert!(RECORD
            .parse(r#"{"message":[],"output":{"raw":[1,}}"#)
            .is_err());
    }
}
