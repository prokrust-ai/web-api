//! Provider-neutral source admission and platform conversion identity.
use kube::KubeSchema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A connection is always in the referring resource's workspace; namespaces are not accepted.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectorReference {
    /// Copy the API group and version from the selected connection. Different providers can use
    /// different API groups.
    #[schemars(length(min = 1, max = 253))]
    pub api_version: String,
    /// Copy the Kubernetes kind from the selected connection to select its provider resource
    /// type.
    #[schemars(length(min = 1, max = 63))]
    pub kind: String,
    /// Use the connection’s Kubernetes name in this workspace. Choose another connection to
    /// change the access scope.
    #[schemars(length(min = 1, max = 253))]
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceSelector {
    /// Use a selector schema version supported by the installed connector. It controls how the
    /// connector validates and interprets `config`.
    #[schemars(length(min = 1, max = 64))]
    pub schema_version: String,
    /// Admission validates these fields and applies defaults from the provider’s selector
    /// schema. For S3 `v1`, change the object path to read another object. For BigQuery `v1`,
    /// choose the dataset and table.
    #[schemars(extend("x-kubernetes-preserve-unknown-fields" = true))]
    pub config: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableSource {
    /// Selects an existing connection in the table's workspace. Choose another connection to
    /// read from a different bucket or project.
    pub connection_ref: ConnectorReference,
    /// Identifies the data within the selected connection. Two tables can use one connection
    /// and select different objects.
    pub selector: SourceSelector,
}

/// Bump when conversion meaning changes, including lineage and timestamp rules.
pub const CONNECTOR_CONVERSION_SEMANTICS: &str = "prokrust.table-conversion/v1;recipe-v1;original-file-byte-provenance;logical-row-aligned-lineage;timestamp-utc-nanoseconds";

pub fn connector_digest<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let bytes = serde_json_canonicalizer::to_vec(value)?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
}

pub fn conversion_semantics_digest() -> String {
    format!(
        "sha256:{}",
        hex::encode(Sha256::digest(CONNECTOR_CONVERSION_SEMANTICS.as_bytes()))
    )
}

/// Source selection is excluded; every admitted conversion field is included.
pub fn table_recipe(spec: &crate::TableSpec) -> Result<Value, serde_json::Error> {
    let mut recipe = serde_json::to_value(spec)?;
    recipe
        .as_object_mut()
        .expect("TableSpec is an object")
        .remove("source");
    Ok(recipe)
}

pub fn connector_definition_digest(
    identity: &Value,
    selector: &SourceSelector,
    recipe: &Value,
) -> Result<String, serde_json::Error> {
    connector_digest(&json!({
        "identity": identity,
        "selector": selector,
        "recipe": recipe,
        "conversionSemanticsDigest": conversion_semantics_digest()
    }))
}
