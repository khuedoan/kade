//! Request schemas are generated on demand, without starting a host.

use crate::api::request::ApiRequest;
use serde_json::{Map, Value};

impl ApiRequest {
    /// Describe all request shapes or one operation. Unknown operations return `None`.
    #[must_use]
    pub fn schema(operation: Option<&str>) -> Option<Value> {
        let mut root = schemars::schema_for!(Self).to_value();
        let Value::Array(groups) = root.as_object_mut()?.remove("anyOf")? else {
            return None;
        };
        let mut methods = Vec::new();
        for mut group in groups {
            methods.append(group["oneOf"].as_array_mut()?);
        }
        root["oneOf"] = Value::Array(methods);
        let Some(name) = operation else {
            return Some(root);
        };
        let mut request = root["oneOf"]
            .as_array_mut()?
            .iter_mut()
            .find(|variant| variant["properties"]["op"]["const"] == name)?
            .take();
        request["$schema"] = root["$schema"].take();
        let mut definitions = Map::new();
        dependencies(&request, root["$defs"].as_object_mut()?, &mut definitions);
        if !definitions.is_empty() {
            request["$defs"] = Value::Object(definitions);
        }
        Some(request)
    }
}

fn dependencies(value: &Value, available: &mut Map<String, Value>, used: &mut Map<String, Value>) {
    match value {
        Value::Object(fields) => {
            if let Some(reference) = fields.get("$ref").and_then(Value::as_str)
                && let Some(name) = reference.strip_prefix("#/$defs/")
                && let Some(definition) = available.remove(name)
            {
                dependencies(&definition, available, used);
                used.insert(name.to_owned(), definition);
            }
            for child in fields.values() {
                dependencies(child, available, used);
            }
        }
        Value::Array(items) => {
            for child in items {
                dependencies(child, available, used);
            }
        }
        _ => {}
    }
}
