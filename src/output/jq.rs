//! Embedded pure-Rust `--jq` evaluator backed by `jaq`.

use jaq_core::load::{Arena, File, Loader};
use jaq_core::{Compiler, Ctx, Vars, data};
use jaq_json::Val;
use serde_json::Value;

use crate::error::{Error, Result};

/// Evaluate a `jq` filter expression against `value`, formatting strings raw
/// and structured values as compact JSON (one result per line).
pub fn eval_jq(expr: &str, value: &Value) -> Result<String> {
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());

    let loader = Loader::new(defs);
    let arena = Arena::default();
    let program = File {
        code: expr,
        path: (),
    };
    let modules = loader.load(&arena, program).map_err(|errs| Error::Usage {
        message: format!("invalid --jq expression \"{expr}\": {errs:?}"),
    })?;
    let filter = Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|errs| Error::Usage {
            message: format!("failed to compile --jq expression \"{expr}\": {errs:?}"),
        })?;

    let encoded = serde_json::to_vec(value)?;
    let input = jaq_json::read::parse_single(&encoded).map_err(|err| Error::Decode {
        what: "jq input".into(),
        message: err.to_string(),
    })?;

    let ctx = Ctx::<data::JustLut<Val>>::new(&filter.lut, Vars::new([]));
    let mut lines = Vec::new();
    for item in filter.id.run((ctx, input)).map(jaq_core::unwrap_valr) {
        let val = item.map_err(|err| Error::Usage {
            message: format!("jq runtime error: {err}"),
        })?;
        match &val {
            Val::TStr(bytes) | Val::BStr(bytes) => {
                lines.push(String::from_utf8_lossy(bytes).into_owned());
            }
            _ => lines.push(val.to_string()),
        }
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn eval_jq_filters_arrays_objects_and_raw_strings() {
        let data = json!([
            {"number": "10", "state": "open", "title": "First"},
            {"number": "11", "state": "closed", "title": "Second"}
        ]);
        let out = eval_jq(".[] | select(.state == \"open\") | .title", &data).unwrap();
        assert_eq!(out, "First");

        let count = eval_jq("length", &data).unwrap();
        assert_eq!(count, "2");
    }
}
