//! `openapi.json` describes exactly the `/api/v1` routes the application registers.

use std::collections::BTreeSet;

use laravel::testing::prelude::*;
use serde_json::Value;

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

fn spec() -> Value {
    serde_json::from_str(include_str!("../openapi.json")).expect("openapi.json is valid JSON")
}

fn operation(method: &str, path: &str) -> String {
    format!("{} {path}", method.to_ascii_uppercase())
}

#[laravel::test]
async fn the_spec_and_the_routes_match(app: Application) -> laravel::Result<()> {
    let registered: BTreeSet<String> = app
        .routes()
        .iter()
        .flat_map(|route| {
            let path = format!("/{}", route.uri.trim_start_matches('/'));
            route
                .methods
                .iter()
                .filter(|method| METHODS.iter().any(|known| method.eq_ignore_ascii_case(known)))
                .filter(|_| path.starts_with("/api/v1/"))
                .map(|method| operation(method, &path))
                .collect::<Vec<_>>()
        })
        .collect();
    let spec = spec();
    let documented: BTreeSet<String> = spec["paths"]
        .as_object()
        .expect("`paths` is an object")
        .iter()
        .flat_map(|(path, item)| {
            METHODS
                .iter()
                .filter(|method| item.get(**method).is_some())
                .map(|method| operation(method, path))
        })
        .collect();

    assert!(!registered.is_empty(), "no /api/v1 routes are registered");
    let missing: Vec<_> = registered.difference(&documented).collect();
    assert!(missing.is_empty(), "routes missing from openapi.json: {missing:#?}");
    let stale: Vec<_> = documented.difference(&registered).collect();
    assert!(
        stale.is_empty(),
        "openapi.json has operations with no route: {stale:#?}"
    );

    Ok(())
}

#[test]
fn every_reference_in_the_spec_resolves() {
    fn check(value: &Value, spec: &Value) {
        match value {
            Value::Object(fields) => {
                if let Some(target) = fields.get("$ref").and_then(Value::as_str) {
                    let pointer = target.strip_prefix('#').expect("references are local");
                    assert!(spec.pointer(pointer).is_some(), "unresolved reference {target}");
                }
                fields.values().for_each(|value| check(value, spec));
            }
            Value::Array(items) => items.iter().for_each(|value| check(value, spec)),
            _ => {}
        }
    }

    let spec = spec();
    check(&spec, &spec);
}
