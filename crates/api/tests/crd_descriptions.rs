use prokrust_api::crds;
use serde_json::Value;

fn assert_description(schema: &Value, path: &str) {
    let description = schema["description"].as_str().unwrap_or("").trim();
    assert!(
        !description.is_empty() && !description.starts_with("Auto-generated derived type"),
        "missing public description for {path}"
    );
}

fn check_spec_fields(schema: &Value, path: &str) {
    if let Some(fields) = schema["properties"].as_object() {
        for (name, field) in fields {
            let child = format!("{path}.{name}");
            assert_description(field, &child);
            check_spec_fields(field, &child);
        }
    }
    if schema["items"].is_object() {
        check_spec_fields(&schema["items"], &format!("{path}[]"));
    }
    if schema["additionalProperties"].is_object() {
        check_spec_fields(&schema["additionalProperties"], &format!("{path}[key]"));
    }
}

#[test]
fn public_crds_describe_the_resource_and_its_configuration() {
    for crd in crds() {
        let kind = &crd.spec.names.kind;
        for version in &crd.spec.versions {
            let path = format!("{kind}/{}", version.name);
            let schema = serde_json::to_value(
                version
                    .schema
                    .as_ref()
                    .unwrap()
                    .open_api_v3_schema
                    .as_ref()
                    .unwrap(),
            )
            .unwrap();
            assert_description(&schema, &path);
            let spec = &schema["properties"]["spec"];
            assert_description(spec, &format!("{path}.spec"));
            check_spec_fields(spec, &format!("{path}.spec"));
        }
    }
}
