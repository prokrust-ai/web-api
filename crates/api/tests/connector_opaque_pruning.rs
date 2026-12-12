//! Regression for Kubernetes' additionalProperties pruning boundary. The same
//! payloads are also checked against the upstream Kubernetes pruning library.
use prokrust_api::{
    SnapshotBuildStatus, SourceSelector, TableProfileSpec, TableProfileStatus, crds,
};
use serde_json::{Value, json};

const OPAQUE_PATHS: &[(&str, &[&str])] = &[
    ("SnapshotBuild", &["status", "connector"]),
    ("TableProfile", &["spec", "request"]),
    ("TableProfile", &["spec", "execution"]),
    ("TableProfile", &["status", "accounting"]),
    ("TableProfile", &["status", "result"]),
    ("TableProfile", &["status", "failure"]),
    ("TableProfile", &["status", "execution"]),
    ("Table", &["spec", "source", "selector", "config"]),
];

fn payload() -> Value {
    json!({
        "identity": {"connection": {"uid": "frozen-source"}, "epochs": [1, 2]},
        "objects": [{"grant": {"key": "grant.json", "version": "1794048173875023014"}}],
        "nullable": null, "emptyObject": {}, "emptyArray": [],
        "scalar": "retained", "enabled": true, "count": "18446744073709551615"
    })
}

fn field_schema<'a>(root: &'a Value, path: &[&str]) -> &'a Value {
    path.iter()
        .fold(root, |schema, part| &schema["properties"][*part])
}

// Mirrors the Kubernetes structural pruner's documented boundary, rather than
// JSON Schema validation (which alone cannot detect destructive pruning).
// Source: apiextensions-apiserver/pkg/apiserver/schema/pruning/algorithm.go.
fn prune(value: &mut Value, schema: Option<&Value>) {
    let preserved = schema.is_some_and(|s| s["x-kubernetes-preserve-unknown-fields"] == true);
    match value {
        Value::Object(object) => {
            object.retain(|name, value| {
                if let Some(property) = schema
                    .and_then(|s| s.get("properties"))
                    .and_then(|properties| properties.get(name))
                {
                    prune(value, Some(property));
                } else if let Some(additional) = schema.and_then(|s| s.get("additionalProperties"))
                {
                    prune(value, additional.is_object().then_some(additional));
                } else if !preserved {
                    return false;
                }
                true
            });
        }
        Value::Array(items) => {
            for item in items {
                prune(item, schema.and_then(|s| s.get("items")));
            }
        }
        _ => {}
    }
}

#[test]
fn opaque_connector_fields_preserve_nested_values_after_pruning() {
    let generated = crds();
    for (kind, path) in OPAQUE_PATHS {
        let crd = generated
            .iter()
            .find(|c| c.spec.names.kind == *kind)
            .unwrap();
        let serialized = serde_json::to_value(crd).unwrap();
        let root = &serialized["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        let schema = field_schema(root, path);
        assert_eq!(schema["type"], "object", "{kind} {path:?}");
        assert_eq!(schema["x-kubernetes-preserve-unknown-fields"], true);
        assert_eq!(schema["maxProperties"], 1_024);
        assert!(
            schema.get("additionalProperties").is_none(),
            "{kind} {path:?}"
        );
        let original = payload();
        let mut persisted = original.clone();
        prune(&mut persisted, Some(schema));
        assert_eq!(persisted, original, "{kind} {path:?}");

        // The previously shipped shape accepts JSON yet destroys nested values.
        let mut broken = schema.clone();
        broken["additionalProperties"] = json!(true);
        let mut lost = original.clone();
        prune(&mut lost, Some(&broken));
        assert_eq!(lost["identity"], json!({}));
        assert_eq!(lost["objects"], json!([{}]));
        assert_eq!(lost["scalar"], "retained");
    }
}

#[test]
fn preserved_payloads_roundtrip_through_real_connector_and_profile_types() {
    let original = payload();
    let selector = json!({"schemaVersion":"v1", "config":original});
    let decoded: SourceSelector = serde_json::from_value(selector.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), selector);
    let build: SnapshotBuildStatus = serde_json::from_value(json!({"connector": {
        "scanInputs": original, "snapshotDependencies": original
    }}))
    .unwrap();
    assert_eq!(build.connector["scanInputs"], original);
    assert_eq!(
        serde_json::to_value(build).unwrap()["connector"]["snapshotDependencies"],
        original
    );
    let request = json!({
        "workspaceUid":"workspace", "scopeDigest":"scope", "bodyDigest":"body",
        "idempotencyExpiresAt":"2026-12-07T00:00:00Z", "referenceTime":"2026-11-07T00:00:00Z",
        "request":original, "execution":original
    });
    let spec: TableProfileSpec = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(spec).unwrap(), request);
    let status: TableProfileStatus = serde_json::from_value(json!({
        "accounting":original,"result":original,"failure":original,"execution":original
    }))
    .unwrap();
    let returned = serde_json::to_value(status).unwrap();
    for key in ["accounting", "result", "failure", "execution"] {
        assert_eq!(returned[key], original);
    }
    assert!(
        serde_json::from_value::<SourceSelector>(json!({
            "schemaVersion":"v1", "config":original, "unknownTypedField":true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<SnapshotBuildStatus>(json!({
            "connector":original, "unknownTypedField":true
        }))
        .is_err()
    );
}

#[test]
fn typed_maps_remain_typed_and_status_optionality_is_preserved() {
    let generated = crds();
    let profile = generated
        .iter()
        .find(|c| c.spec.names.kind == "TableProfile")
        .unwrap();
    let value = serde_json::to_value(profile).unwrap();
    let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
    for name in ["accounting", "result", "failure"] {
        assert_eq!(field_schema(root, &["status", name])["nullable"], true);
    }
    let table = generated
        .iter()
        .find(|c| c.spec.names.kind == "Table")
        .unwrap();
    let value = serde_json::to_value(table).unwrap();
    let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
    let selector = field_schema(root, &["spec", "source", "selector"]);
    assert!(
        selector
            .get("x-kubernetes-preserve-unknown-fields")
            .is_none()
    );
    let metadata = field_schema(root, &["metadata"]);
    assert!(
        metadata
            .get("x-kubernetes-preserve-unknown-fields")
            .is_none()
    );
    let graph = generated
        .iter()
        .find(|c| c.spec.names.kind == "Graph")
        .unwrap();
    let value = serde_json::to_value(graph).unwrap();
    let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
    let tables = field_schema(root, &["spec", "tables"]);
    assert_eq!(tables["additionalProperties"]["type"], "object");
    assert!(tables.get("x-kubernetes-preserve-unknown-fields").is_none());
    let build = generated
        .iter()
        .find(|c| c.spec.names.kind == "SnapshotBuild")
        .unwrap();
    let value = serde_json::to_value(build).unwrap();
    assert!(
        value["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["x-kubernetes-validations"]
            .to_string()
            .contains("self.spec.request == oldSelf.spec.request")
    );
}
