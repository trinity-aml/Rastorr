//! The tools as clients see them, and the check of arguments against that.

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// The list of the Go server, one tool per line. Clients show it to the assistant word by word,
/// and in this order.
static LIST: LazyLock<Box<RawValue>> = LazyLock::new(|| {
    // events are lines
    let list = include_str!("tools.json").replace('\n', "");
    RawValue::from_string(list).expect("the list of tools is valid")
});

static TOOLS: LazyLock<BTreeMap<String, Tool>> = LazyLock::new(|| {
    let tools: Vec<Tool> = serde_json::from_str(LIST.get()).expect("the list of tools is valid");
    tools.into_iter().map(|tool| (tool.name.clone(), tool)).collect()
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    input_schema: Schema,
}

#[derive(Deserialize)]
struct Schema {
    #[serde(default)]
    properties: BTreeMap<String, Property>,
    #[serde(default)]
    required: Vec<String>,
}

#[derive(Deserialize)]
struct Property {
    r#type: Types,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Types {
    One(String),
    Any(Vec<String>),
}

impl Types {
    fn check(&self, value: &Value) -> Result<(), String> {
        let is = type_of(value);
        // whole numbers are numbers, too
        let fits = |wanted: &String| wanted == is || (wanted == "number" && is == "integer");
        let shown = match value {
            Value::Null => "null".to_owned(),
            Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        match self {
            Self::One(wanted) if !fits(wanted) => Err(format!("type: {shown} has type {is:?}, want {wanted:?}")),
            Self::Any(wanted) if !wanted.iter().any(fits) => {
                Err(format!("type: {shown} has type {is:?}, want one of {:?}", wanted.join(", ")))
            }
            _ => Ok(()),
        }
    }
}

pub fn list() -> &'static RawValue {
    &LIST
}

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.get(name)
}

impl Tool {
    /// Checks arguments. Whole numbers may be written as `2.0`, which becomes `2`.
    pub fn check(&self, arguments: Option<Value>) -> Result<Value, String> {
        let mut arguments = match arguments {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err("validating \"arguments\": not an object".to_owned()),
        };
        self.check_all(&mut arguments).map_err(|err| format!("validating \"arguments\": validating root: {err}"))?;
        Ok(Value::Object(arguments))
    }

    fn check_all(&self, arguments: &mut Map<String, Value>) -> Result<(), String> {
        let Schema { properties, required } = &self.input_schema;
        for (name, property) in properties {
            if let Some(value) = arguments.get_mut(name) {
                property.r#type.check(value).map_err(|err| format!("validating /properties/{name}: {err}"))?;
                if let ("integer", Some(number)) = (type_of(value), value.as_f64()) && !value.is_i64() {
                    *value = Value::Number(Number::from(number as i64));
                }
            }
        }
        let unknown: Vec<&str> = arguments.keys().filter(|name| !properties.contains_key(*name)).map(String::as_str).collect();
        if !unknown.is_empty() {
            return Err(format!("unexpected additional properties {}", go_list(&unknown)));
        }
        let missing: Vec<&str> = required.iter().filter(|name| !arguments.contains_key(*name)).map(String::as_str).collect();
        if !missing.is_empty() {
            return Err(format!("required: missing properties: {}", go_list(&missing)));
        }
        Ok(())
    }
}

/// Strings as Go's `%q` writes them: `["a" "b"]`.
fn go_list(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("{name:?}")).collect();
    format!("[{}]", names.join(" "))
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.as_f64().is_some_and(|number| number.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_are_checked() {
        let check = |tool: &str, arguments: Value| find(tool).unwrap().check(Some(arguments));
        assert_eq!(check("mark_viewed", json!({"hash": "x", "file_index": 2.0, "timecode": 1})), Ok(json!({"hash": "x", "file_index": 2, "timecode": 1})));
        assert_eq!(check("add_torrent", json!({"link": "x", "save": null})), Ok(json!({"link": "x", "save": null})));
        assert_eq!(find("list_torrents").unwrap().check(None), Ok(json!({})));
        for (tool, arguments, want) in [
            ("list_torrents", json!({"b": 1, "a": 1}), "unexpected additional properties [\"a\" \"b\"]"),
            ("mark_viewed", json!({}), "required: missing properties: [\"hash\" \"file_index\"]"),
            ("list_torrents", json!({"search": 5}), "validating /properties/search: type: 5 has type \"integer\", want \"string\""),
            ("mark_viewed", json!({"file_index": 2.5}), "validating /properties/file_index: type: 2.5 has type \"number\", want \"integer\""),
            ("add_torrent", json!({"save": "yes"}), "validating /properties/save: type: yes has type \"string\", want one of \"null, boolean\""),
        ] {
            assert_eq!(check(tool, arguments).unwrap_err(), format!("validating \"arguments\": validating root: {want}"));
        }
        assert!(check("list_torrents", json!([1])).is_err());
    }
}
