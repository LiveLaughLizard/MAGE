//! Tool schemas, cleaned up for the provider that receives them. Tools (MCP servers'
//! especially) bring JSON Schema that some providers refuse outright: Gemini takes a
//! subset, Moonshot wants a type on every property, Anthropic only plain property
//! names, llama.cpp a `properties` on every object. Each fix keeps the schema's
//! meaning; property names that had to change are mapped back in the model's calls.

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// OpenAI-compatible servers: the general fixes only.
    OpenAi,
    /// The Messages API.
    Anthropic,
    /// Gemini and Gemma (through Google's OpenAI-compatible API or a gateway).
    Gemini,
    /// Kimi / Moonshot.
    Moonshot,
}

impl Flavor {
    pub fn pick(anthropic_api: bool, model: &str) -> Flavor {
        use super::family::Family;
        if anthropic_api {
            return Flavor::Anthropic;
        }
        match super::family::of(model) {
            Family::Gemini | Family::Gemma => Flavor::Gemini,
            Family::Kimi => Flavor::Moonshot,
            _ => Flavor::OpenAi,
        }
    }
}

/// A property name every provider accepts (`^[A-Za-z0-9_.-]{1,64}$`).
fn plain_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The name a property goes by on the wire.
fn wire_key(key: &str) -> String {
    if plain_key(key) {
        return key.to_owned();
    }
    let mut out: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push('_');
    }
    if out.len() > 56 {
        out.truncate(56);
    }
    // A short hash keeps two names that clean up alike apart.
    let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    });
    format!("{out}_{:06x}", hash & 0xffffff)
}

/// Fixes learned from a provider's refusals (see [`super::adapt`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Strip {
    /// `pattern` and `format`, which grammar-based servers (llama.cpp) can't compile.
    pub patterns: bool,
    /// Enum values containing `/` (xAI's grammar compiler).
    pub slash_enums: bool,
}

#[cfg(test)]
pub fn sanitize(schema: &Value, flavor: Flavor) -> Value {
    sanitize_with(schema, flavor, Strip::default())
}

pub fn sanitize_with(schema: &Value, flavor: Flavor, strip: Strip) -> Value {
    let mut out = schema.clone();
    if !out.is_object() {
        out = json!({});
    }
    // Gemini and Moonshot don't follow references: write them out in place.
    if matches!(flavor, Flavor::Gemini | Flavor::Moonshot) {
        inline_refs(&mut out);
    }
    if strip.patterns || strip.slash_enums {
        strip_features(&mut out, strip);
    }
    // The top level is always an object.
    {
        let root = out.as_object_mut().expect("an object");
        if flavor == Flavor::Anthropic || flavor == Flavor::Gemini {
            // Neither takes a union at the top.
            for key in ["oneOf", "anyOf", "allOf"] {
                root.remove(key);
            }
        }
        root.insert("type".into(), json!("object"));
        root.entry("properties").or_insert_with(|| json!({}));
    }
    clean(&mut out, flavor);
    out
}

fn clean(node: &mut Value, flavor: Flavor) {
    let Some(map) = node.as_object_mut() else {
        return;
    };
    // A default beside a $ref is refused by some (Fireworks); the ref says enough.
    if map.contains_key("$ref") {
        map.remove("default");
    }
    if flavor == Flavor::Anthropic || flavor == Flavor::Gemini || flavor == Flavor::Moonshot {
        collapse_nullable(map);
    }
    if flavor == Flavor::Gemini {
        gemini(map);
    }
    // Every object lists its properties (llama.cpp needs the field).
    let is_object =
        map.get("type").and_then(Value::as_str) == Some("object") || map.contains_key("properties");
    if is_object {
        map.entry("properties").or_insert_with(|| json!({}));
        if flavor == Flavor::Moonshot {
            map.entry("required").or_insert_with(|| json!([]));
        }
    }
    if flavor == Flavor::Moonshot {
        moonshot(map);
    }
    // Rename properties the provider would refuse, keeping `required` in step.
    if let Some(Value::Object(properties)) = map.get_mut("properties") {
        let renamed: Map<String, Value> = std::mem::take(properties)
            .into_iter()
            .map(|(key, value)| (wire_key(&key), value))
            .collect();
        *properties = renamed;
    }
    if let Some(Value::Array(required)) = map.get_mut("required") {
        for name in required.iter_mut() {
            if let Some(key) = name.as_str() {
                *name = json!(wire_key(key));
            }
        }
    }
    for (key, value) in map.iter_mut() {
        match key.as_str() {
            "properties" | "$defs" | "definitions" | "patternProperties" => {
                if let Value::Object(children) = value {
                    for child in children.values_mut() {
                        clean(child, flavor);
                    }
                }
            }
            "items" | "additionalProperties" | "not" => clean(value, flavor),
            "anyOf" | "oneOf" | "allOf" | "prefixItems" => {
                if let Value::Array(children) = value {
                    for child in children.iter_mut() {
                        clean(child, flavor);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Replaces local `$ref`s (`#/$defs/X`, `#/definitions/X`) with what they point at.
/// A reference back into itself (a recursive type) stops at a plain object.
fn inline_refs(root: &mut Value) {
    let mut defs = Map::new();
    for key in ["$defs", "definitions"] {
        if let Some(Value::Object(found)) = root.as_object_mut().and_then(|r| r.remove(key)) {
            for (name, def) in found {
                defs.insert(format!("#/{key}/{name}"), def);
            }
        }
    }
    if defs.is_empty() {
        return;
    }
    fn walk(node: &mut Value, defs: &Map<String, Value>, stack: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                if let Some(Value::String(target)) = map.get("$ref").cloned() {
                    map.remove("$ref");
                    match defs.get(&target) {
                        Some(def) if !stack.contains(&target) && stack.len() < 8 => {
                            let mut inlined = def.clone();
                            stack.push(target);
                            walk(&mut inlined, defs, stack);
                            stack.pop();
                            if let Value::Object(fields) = inlined {
                                for (k, v) in fields {
                                    map.entry(k).or_insert(v);
                                }
                            }
                        }
                        // Recursive (or unknown): an object, said plainly.
                        _ => {
                            map.entry("type").or_insert_with(|| json!("object"));
                            map.entry("description")
                                .or_insert_with(|| json!("(nested value of the same shape)"));
                        }
                    }
                }
                for value in map.values_mut() {
                    walk(value, defs, stack);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, defs, stack);
                }
            }
            _ => {}
        }
    }
    walk(root, &defs, &mut Vec::new());
}

/// Removes the schema features a provider's grammar compiler refused.
fn strip_features(node: &mut Value, strip: Strip) {
    match node {
        Value::Object(map) => {
            if strip.patterns {
                map.remove("pattern");
                if map.get("format").is_some_and(Value::is_string) {
                    map.remove("format");
                }
            }
            if strip.slash_enums
                && let Some(Value::Array(values)) = map.get_mut("enum")
            {
                values.retain(|v| !v.as_str().is_some_and(|s| s.contains('/')));
                if values.is_empty() {
                    map.remove("enum");
                }
            }
            for value in map.values_mut() {
                strip_features(value, strip);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_features(item, strip);
            }
        }
        _ => {}
    }
}

/// `anyOf: [X, {type: null}]` (how optional values are often written) becomes X.
fn collapse_nullable(map: &mut Map<String, Value>) {
    for key in ["anyOf", "oneOf"] {
        let Some(Value::Array(branches)) = map.get(key) else {
            continue;
        };
        let rest: Vec<Value> = branches
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) != Some("null"))
            .cloned()
            .collect();
        if rest.len() == branches.len() {
            continue;
        }
        if rest.len() == 1 {
            map.remove(key);
            if let Value::Object(only) = &rest[0] {
                for (k, v) in only {
                    map.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
        } else {
            map.insert(key.into(), Value::Array(rest));
        }
    }
    // `type: ["string", "null"]` likewise.
    if let Some(Value::Array(types)) = map.get("type") {
        let rest: Vec<Value> = types.iter().filter(|t| *t != "null").cloned().collect();
        match rest.len() {
            0 => {}
            1 => {
                map.insert("type".into(), rest[0].clone());
            }
            _ => {
                map.insert("type".into(), Value::Array(rest));
            }
        }
    }
}

/// Gemini's subset of JSON Schema.
fn gemini(map: &mut Map<String, Value>) {
    for key in [
        "$schema",
        "$id",
        "$comment",
        "additionalProperties",
        "examples",
        "patternProperties",
        "unevaluatedProperties",
        "dependentRequired",
        "if",
        "then",
        "else",
    ] {
        map.remove(key);
    }
    if let Some(constant) = map.remove("const") {
        map.insert("enum".into(), json!([constant]));
    }
    // Several types: the first that isn't null.
    if let Some(Value::Array(types)) = map.get("type") {
        let first = types.iter().find(|t| *t != "null").cloned();
        match first {
            Some(t) => map.insert("type".into(), t),
            None => map.remove("type"),
        };
    }
    // Enum values are strings.
    if let Some(Value::Array(values)) = map.get_mut("enum") {
        for value in values.iter_mut() {
            if !value.is_string() {
                *value = json!(value.to_string().trim_matches('"'));
            }
        }
        map.insert("type".into(), json!("string"));
    }
    // Draft-04 style boolean exclusive bounds aren't understood; the plain bound stays.
    for flag in ["exclusiveMinimum", "exclusiveMaximum"] {
        if map.get(flag).is_some_and(Value::is_boolean) {
            map.remove(flag);
        }
    }
    let kind = map.get("type").and_then(Value::as_str).map(str::to_owned);
    match kind.as_deref() {
        Some("array") => {
            // Tuples become a list of one kind; a list says what it holds.
            if let Some(Value::Array(tuple)) = map.remove("items") {
                let first = tuple
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| json!({"type": "string"}));
                map.insert("items".into(), first);
            }
            map.entry("items")
                .or_insert_with(|| json!({"type": "string"}));
        }
        Some("object") | None => {}
        Some(_) => {
            // Object keywords on a non-object are refused.
            map.remove("properties");
            map.remove("required");
        }
    }
    // `required` names only declared properties.
    let declared: Option<Vec<String>> = map
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect());
    if let Some(Value::Array(required)) = map.get_mut("required") {
        match declared {
            Some(declared) => {
                required.retain(|r| r.as_str().is_some_and(|r| declared.iter().any(|d| d == r)))
            }
            None => required.clear(),
        }
    }
}

/// Moonshot (Kimi): a type on every property, none beside anyOf, no nulls in enums.
fn moonshot(map: &mut Map<String, Value>) {
    if map.contains_key("anyOf") {
        map.remove("type");
    } else if !map.contains_key("type") && !map.contains_key("$ref") {
        let inferred = if map.contains_key("properties") {
            "object"
        } else if map.contains_key("items") {
            "array"
        } else if let Some(Value::Array(values)) = map.get("enum") {
            if values.iter().all(Value::is_number) {
                "number"
            } else if values.iter().all(Value::is_boolean) {
                "boolean"
            } else {
                "string"
            }
        } else {
            "string"
        };
        map.insert("type".into(), json!(inferred));
    }
    if let Some(Value::Array(values)) = map.get_mut("enum") {
        values.retain(|v| !v.is_null() && v.as_str() != Some(""));
    }
    // Tuples aren't accepted: one item schema.
    if let Some(Value::Array(tuple)) = map.remove("items") {
        let first = tuple
            .into_iter()
            .next()
            .unwrap_or_else(|| json!({"type": "string"}));
        map.insert("items".into(), first);
    }
}

/// Puts back the property names `sanitize` changed, in a tool call's input, using
/// the tool's original schema.
pub fn restore_keys(input: &mut Value, schema: &Value) {
    let (Some(object), Some(properties)) = (
        input.as_object_mut(),
        schema.get("properties").and_then(Value::as_object),
    ) else {
        return;
    };
    for (key, child) in properties {
        let wire = wire_key(key);
        if wire != *key
            && let Some(value) = object.remove(&wire)
        {
            object.insert(key.clone(), value);
        }
        if let Some(value) = object.get_mut(key) {
            restore_keys(value, child);
            if let (Some(items), Some(list)) = (child.get("items"), value.as_array_mut()) {
                for item in list {
                    restore_keys(item, items);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mcp_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "limit": {"anyOf": [{"type": "integer"}, {"type": "null"}], "default": 10},
                "mode": {"enum": ["a", 2, null]},
                "tags": {"type": "array"},
                "x-api.version": {"type": "string"},
                "filter": {"type": ["object", "null"], "properties": {"$key": {"type": "string"}}},
                "nothing": {"type": "object"}
            },
            "required": ["query", "missing", "x-api.version"],
            "additionalProperties": false,
            "$schema": "http://json-schema.org/draft-07/schema#"
        })
    }

    #[test]
    fn gemini_gets_its_subset() {
        let out = sanitize(&mcp_schema(), Flavor::Gemini);
        assert!(out.get("$schema").is_none() && out.get("additionalProperties").is_none());
        let p = &out["properties"];
        assert_eq!(p["limit"]["type"], "integer");
        assert!(p["limit"].get("anyOf").is_none());
        assert_eq!(p["mode"]["type"], "string");
        assert_eq!(p["mode"]["enum"], json!(["a", "2", "null"]));
        assert_eq!(p["tags"]["items"], json!({"type": "string"}));
        assert_eq!(p["filter"]["type"], "object");
        assert_eq!(p["nothing"]["properties"], json!({}));
        // `required` only names what's declared.
        assert_eq!(out["required"], json!(["query", "x-api.version"]));
    }

    #[test]
    fn moonshot_types_everything() {
        let out = sanitize(&mcp_schema(), Flavor::Moonshot);
        let p = &out["properties"];
        assert_eq!(p["mode"]["type"], "string");
        assert_eq!(p["mode"]["enum"], json!(["a", 2]));
        assert_eq!(p["nothing"]["required"], json!([]));
        assert_eq!(p["limit"]["type"], "integer");
    }

    #[test]
    fn odd_property_names_go_plain_and_come_back() {
        let original = mcp_schema();
        let out = sanitize(&original, Flavor::Anthropic);
        let filter = &out["properties"]["filter"]["properties"];
        let wire = filter.as_object().unwrap().keys().next().unwrap().clone();
        assert!(plain_key(&wire) && wire != "$key");
        // A call using the wire names gets the real ones back.
        let mut input = json!({"query": "q", "filter": {wire.clone(): "v"}});
        restore_keys(&mut input, &original);
        assert_eq!(input, json!({"query": "q", "filter": {"$key": "v"}}));
        // Plain names are left alone everywhere.
        assert!(out["properties"].get("x-api.version").is_some());
    }

    #[test]
    fn references_are_written_out_for_gemini_and_moonshot() {
        let schema = json!({
            "type": "object",
            "properties": {
                "user": {"$ref": "#/$defs/User"},
                "path": {"type": "string", "pattern": "^/", "format": "uri"}
            },
            "$defs": {
                "User": {"type": "object", "properties": {
                    "name": {"type": "string"},
                    "manager": {"$ref": "#/$defs/User"}
                }}
            }
        });
        let out = sanitize(&schema, Flavor::Gemini);
        assert!(out.get("$defs").is_none());
        let user = &out["properties"]["user"];
        assert_eq!(user["properties"]["name"]["type"], "string");
        // The recursion stops at a plain object.
        assert_eq!(user["properties"]["manager"]["type"], "object");
        assert!(user["properties"]["manager"].get("$ref").is_none());
        assert!(!out.to_string().contains("$ref"));
        // Others keep their references.
        assert!(
            sanitize(&schema, Flavor::OpenAi)
                .to_string()
                .contains("$ref")
        );
        // Learned strips.
        let stripped = sanitize_with(
            &json!({"type": "object", "properties": {"path": {"type": "string", "pattern": "^/"}, "model": {"enum": ["a/b", "c"]}}}),
            Flavor::OpenAi,
            Strip {
                patterns: true,
                slash_enums: true,
            },
        );
        assert!(stripped["properties"]["path"].get("pattern").is_none());
        assert_eq!(stripped["properties"]["model"]["enum"], json!(["c"]));
    }

    #[test]
    fn the_top_is_an_object_with_properties() {
        assert_eq!(
            sanitize(&json!({"oneOf": [{}]}), Flavor::Anthropic),
            json!({"type": "object", "properties": {}})
        );
        assert_eq!(
            sanitize(&Value::Null, Flavor::OpenAi),
            json!({"type": "object", "properties": {}})
        );
    }
}
