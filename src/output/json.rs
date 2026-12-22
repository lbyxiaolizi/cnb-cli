//! JSON field projection helpers (`--json field1,field2` and `-excluded`).

use serde::Serialize;
use serde_json::{Map, Value};

use crate::error::Result;

/// Narrow a serializable value to `fields`, preserving field order.
pub fn project_fields<T: Serialize>(value: &T, fields: &[String]) -> Result<Value> {
    let base = serde_json::to_value(value)?;
    if fields.is_empty() {
        return Ok(base);
    }
    let (excludes, includes): (Vec<&String>, Vec<&String>) =
        fields.iter().partition(|f| f.starts_with('-'));
    let excludes: Vec<&str> = excludes.iter().map(|f| &f[1..]).collect();

    if !excludes.is_empty() && includes.is_empty() {
        return Ok(strip_fields(base, &excludes));
    }

    let pick_list = if includes.is_empty() {
        fields.to_vec()
    } else {
        includes.into_iter().cloned().collect()
    };

    Ok(match base {
        Value::Array(items) => Value::Array(items.iter().map(|i| pick(i, &pick_list)).collect()),
        other => pick(&other, &pick_list),
    })
}

fn strip_fields(base: Value, excludes: &[&str]) -> Value {
    match base {
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|mut item| {
                    if let Some(obj) = item.as_object_mut() {
                        for f in excludes {
                            obj.remove(*f);
                        }
                    }
                    item
                })
                .collect(),
        ),
        mut obj => {
            if let Some(map) = obj.as_object_mut() {
                for f in excludes {
                    map.remove(*f);
                }
            }
            obj
        }
    }
}

fn pick(value: &Value, fields: &[String]) -> Value {
    let mut out = Map::new();
    for field in fields {
        let key = field.as_str();
        let val = match key.split_once('.') {
            Some((head, tail)) => value.get(head).and_then(|v| dig(v, tail)),
            None => value.get(key).cloned(),
        };
        out.insert(key.to_string(), val.unwrap_or(Value::Null));
    }
    Value::Object(out)
}

/// Walk a dotted path through nested JSON objects.
pub(crate) fn dig(value: &Value, path: &str) -> Option<Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current.clone())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn field_projection_keeps_order_and_supports_nesting() {
        let value = json!({"number":"1","title":"t","author":{"username":"bob"}});
        let out = project_fields(&value, &["title".into(), "author.username".into()]).unwrap();
        assert_eq!(out, json!({"title":"t","author.username":"bob"}));
    }

    #[test]
    fn field_projection_excludes_with_leading_dash() {
        let value = json!({"a":1,"b":2});
        let out = project_fields(&value, &["-b".into()]).unwrap();
        assert_eq!(out, json!({"a":1}));
    }

    #[test]
    fn missing_fields_become_null() {
        let value = json!({"a":1});
        let out = project_fields(&value, &["nope".into()]).unwrap();
        assert_eq!(out, json!({"nope":null}));
    }

    #[test]
    fn projection_applies_per_array_element() {
        let value = json!([{"n":"1"},{"n":"2"}]);
        let out = project_fields(&value, &["n".into()]).unwrap();
        assert_eq!(out, json!([{"n":"1"},{"n":"2"}]));
    }
}
