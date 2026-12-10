//! Zero-dependency OpenAPI 3.0 response payload validator (docs/RELIABILITY.md, Layer 3).
//!
//! Validates live JSON responses returned by `TestApp` against the schemas
//! declared in the embedded `openapi/dist/urlet.en.json` contract.

use serde_json::Value;

/// Validate `body` against the response schema for `(method, path, status)` in
/// the embedded English OpenAPI contract, returning every schema mismatch found.
pub fn validate_response(method: &str, path: &str, status: u16, body: &Value) -> Vec<String> {
    let doc: Value = serde_json::from_str(urlet::assets::OPENAPI_EN).expect("openapi parses");
    let method_lower = method.to_ascii_lowercase();
    let status_key = status.to_string();

    let operation = &doc["paths"][path][&method_lower];
    assert!(
        operation.is_object(),
        "OpenAPI contract has no operation `{method} {path}`"
    );

    let responses = operation["responses"]
        .as_object()
        .unwrap_or_else(|| panic!("OpenAPI `{method} {path}` has no responses"));
    let response = responses
        .get(&status_key)
        .or_else(|| responses.get("default"))
        .unwrap_or_else(|| {
            panic!(
                "OpenAPI `{method} {path}` does not document status {status_key} (documented: {:?})",
                responses.keys().collect::<Vec<_>>()
            )
        });
    let resolved_response = resolve_ref(&doc, response);
    let schema = &resolved_response["content"]["application/json"]["schema"];
    assert!(
        schema.is_object(),
        "OpenAPI `{method} {path}` status {status_key} has no application/json schema"
    );

    let mut errors = Vec::new();
    validate_value(&doc, schema, body, "$", &mut errors);
    errors
}

/// Validate `body` against the response schema for `(method, path, status)` in
/// the embedded English OpenAPI contract.
pub fn assert_matches_response(method: &str, path: &str, status: u16, body: &Value) {
    let errors = validate_response(method, path, status, body);
    assert!(
        errors.is_empty(),
        "OpenAPI response schema violation for `{method} {path}` ({status}):\n  {}\nactual body:\n{}",
        errors.join("\n  "),
        serde_json::to_string_pretty(body).unwrap_or_default()
    );
}

fn resolve_ref<'a>(doc: &'a Value, node: &'a Value) -> &'a Value {
    let Some(pointer) = node.get("$ref").and_then(Value::as_str) else {
        return node;
    };
    let path = pointer
        .strip_prefix('#')
        .unwrap_or_else(|| panic!("only local #/ $refs are supported, got `{pointer}`"));
    let target = doc
        .pointer(path)
        .unwrap_or_else(|| panic!("broken OpenAPI $ref `{pointer}`"));
    resolve_ref(doc, target)
}

fn validate_value(
    doc: &Value,
    raw_schema: &Value,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    let schema = resolve_ref(doc, raw_schema);

    if value.is_null() {
        let nullable = schema
            .get("nullable")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || schema.get("type").and_then(Value::as_str) == Some("null")
            || schema
                .get("type")
                .and_then(Value::as_array)
                .is_some_and(|types| types.iter().any(|t| t.as_str() == Some("null")));
        if !nullable {
            // Allow `oneOf`/`anyOf` containing a nullable branch.
            let branch_nullable = ["oneOf", "anyOf"].iter().any(|kw| {
                schema
                    .get(*kw)
                    .and_then(Value::as_array)
                    .is_some_and(|branches| {
                        branches.iter().any(|b| {
                            let mut sub = Vec::new();
                            validate_value(doc, b, value, path, &mut sub);
                            sub.is_empty()
                        })
                    })
            });
            if !branch_nullable {
                errors.push(format!("{path}: got null, but schema is not nullable"));
            }
        }
        return;
    }

    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
        for branch in all_of {
            validate_value(doc, branch, value, path, errors);
        }
    }

    for kw in ["oneOf", "anyOf"] {
        if let Some(branches) = schema.get(kw).and_then(Value::as_array) {
            let matched = branches.iter().any(|branch| {
                let mut sub = Vec::new();
                validate_value(doc, branch, value, path, &mut sub);
                sub.is_empty()
            });
            if !matched {
                errors.push(format!("{path}: value did not match any branch of `{kw}`"));
            }
        }
    }

    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        if !allowed.contains(value) {
            errors.push(format!("{path}: value {value} not in enum {allowed:?}"));
        }
    }

    let allowed_types: Vec<&str> = match schema.get("type") {
        Some(Value::String(kind)) => vec![kind.as_str()],
        Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };

    match allowed_types.as_slice() {
        [] => {}
        [kind] => validate_typed(doc, schema, kind, value, path, errors),
        kinds => {
            let matched = kinds.iter().any(|kind| {
                let mut sub = Vec::new();
                validate_typed(doc, schema, kind, value, path, &mut sub);
                sub.is_empty()
            });
            if !matched {
                errors.push(format!("{path}: expected one of {kinds:?}, got {value}"));
            }
        }
    }
}

fn validate_typed(
    doc: &Value,
    schema: &Value,
    kind: &str,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    match kind {
        "object" => {
            let Some(obj) = value.as_object() else {
                errors.push(format!("{path}: expected object, got {value}"));
                return;
            };
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for req in required.iter().filter_map(Value::as_str) {
                    if !obj.contains_key(req) {
                        errors.push(format!("{path}.{req}: missing required field"));
                    }
                }
            }
            let props = schema.get("properties").and_then(Value::as_object);
            let additional = schema.get("additionalProperties");
            for (key, field_val) in obj {
                let field_path = format!("{path}.{key}");
                if let Some(prop_schema) = props.and_then(|p| p.get(key)) {
                    validate_value(doc, prop_schema, field_val, &field_path, errors);
                } else if let Some(add) = additional {
                    if add.as_bool() == Some(false) {
                        errors.push(format!("{field_path}: unexpected additional property"));
                    } else if add.is_object() {
                        validate_value(doc, add, field_val, &field_path, errors);
                    }
                }
            }
        }
        "array" => {
            let Some(items) = value.as_array() else {
                errors.push(format!("{path}: expected array, got {value}"));
                return;
            };
            if let Some(item_schema) = schema.get("items") {
                for (idx, item) in items.iter().enumerate() {
                    validate_value(doc, item_schema, item, &format!("{path}[{idx}]"), errors);
                }
            }
        }
        "string" => validate_primitive(value.is_string(), "string", value, path, errors),
        "integer" => validate_primitive(
            value.is_i64() || value.is_u64(),
            "integer",
            value,
            path,
            errors,
        ),
        "number" => validate_primitive(value.is_number(), "number", value, path, errors),
        "boolean" => validate_primitive(value.is_boolean(), "boolean", value, path, errors),
        "null" => validate_primitive(value.is_null(), "null", value, path, errors),
        _ => {}
    }
}

fn validate_primitive(
    ok: bool,
    expected: &str,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    if !ok {
        errors.push(format!("{path}: expected {expected}, got {value}"));
    }
}
