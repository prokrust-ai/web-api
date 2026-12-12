//! Native table selection and catalog configuration data.
use crate::LocalObjectReference;
use kube::KubeSchema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LakehouseFormat {
    Iceberg,
    Paimon,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum LakehouseSelector {
    #[default]
    Current,
    SnapshotId {
        id: String,
    },
    Tag {
        name: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "type", deny_unknown_fields, rename_all_fields = "camelCase")]
pub enum LakehouseSource {
    MetadataFile {
        metadata_location: String,
    },
    Warehouse {
        warehouse: String,
        namespace: Vec<String>,
        table: String,
    },
    RestCatalog {
        catalog_ref: LocalObjectReference,
        namespace: Vec<String>,
        table: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LakehouseReadLimits {
    #[schemars(range(min = 1, max = 268435456))]
    pub max_metadata_bytes: u64,
    #[schemars(range(min = 1, max = 10000000))]
    pub max_metadata_entries: u32,
    #[schemars(range(min = 1, max = 4096))]
    pub max_splits: u32,
    #[schemars(range(min = 1, max = 256))]
    pub max_open_requests: u16,
    #[schemars(range(min = 1, max = 1073741824))]
    pub max_delete_state_bytes: u64,
    #[schemars(range(min = 1, max = 1073741824))]
    pub max_merge_state_bytes: u64,
    #[schemars(range(min = 1, max = 9007199254740991u64))]
    pub max_scratch_bytes: u64,
}
impl Default for LakehouseReadLimits {
    fn default() -> Self {
        Self {
            max_metadata_bytes: 64 * 1024 * 1024,
            max_metadata_entries: 1_000_000,
            max_splits: 4096,
            max_open_requests: 16,
            max_delete_state_bytes: 256 * 1024 * 1024,
            max_merge_state_bytes: 256 * 1024 * 1024,
            max_scratch_bytes: 16 * 1024 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[x_kube(
    validation = "(self.format == 'Iceberg' && self.source.type in ['MetadataFile', 'RestCatalog']) || (self.format == 'Paimon' && self.source.type in ['Warehouse', 'RestCatalog'])"
)]
pub struct LakehouseTableSource {
    pub format: LakehouseFormat,
    #[schemars(with = "LakehouseSourceSchema")]
    pub source: LakehouseSource,
    #[serde(default)]
    #[schemars(with = "LakehouseSelectorSchema")]
    pub selector: LakehouseSelector,
    #[serde(default)]
    pub limits: LakehouseReadLimits,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogSecretReference {
    /// Name the workspace Secret containing the approved catalog bearer token. Use the Secret
    /// for this endpoint.
    pub name: String,
    /// Select the key inside that Secret containing the token. Match the key referenced by the
    /// connection.
    pub key: String,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "type", deny_unknown_fields, rename_all_fields = "camelCase")]
pub enum CatalogAuth {
    #[default]
    None,
    BearerSecret {
        secret_ref: CatalogSecretReference,
    },
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[x_kube(
    validation = "self.endpoint.startsWith('https://') && !self.endpoint.contains('@') && !self.endpoint.contains('?') && !self.endpoint.contains('#')"
)]
#[x_kube(
    validation = "self.allowedNamespaces.size() > 0 && self.allowedNamespaces.all(ns, ns.size() > 0 && ns.all(s, s != ''))"
)]
pub struct CatalogConnectionSpec {
    pub endpoint: String,
    #[serde(default)]
    #[schemars(with = "CatalogAuthSchema")]
    pub auth: CatalogAuth,
    pub allowed_namespaces: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_name: Option<String>,
}

impl LakehouseTableSource {
    /// Validate before network access; Kubernetes validation is an additional boundary.
    pub fn validate(&self) -> Result<(), String> {
        let text = |s: &str| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
        let identity = |ns: &[String], table: &str| {
            !ns.is_empty() && ns.len() <= 32 && ns.iter().all(|s| text(s)) && text(table)
        };
        let object = |s: &str| {
            (s.starts_with("s3://") || s.starts_with("gs://"))
                && s.len() <= 8192
                && !s.chars().any(char::is_control)
                && !s.contains(['?', '#', '@', '\\'])
                && !s.split('/').any(|part| part == "." || part == "..")
        };
        let valid_source = match (&self.format, &self.source) {
            (LakehouseFormat::Iceberg, LakehouseSource::MetadataFile { metadata_location }) => {
                object(metadata_location)
            }
            (
                LakehouseFormat::Paimon,
                LakehouseSource::Warehouse {
                    warehouse,
                    namespace,
                    table,
                },
            ) => object(warehouse) && identity(namespace, table),
            (
                _,
                LakehouseSource::RestCatalog {
                    catalog_ref,
                    namespace,
                    table,
                },
            ) => text(&catalog_ref.name) && identity(namespace, table),
            _ => false,
        };
        if !valid_source {
            return Err("lakehouse source is invalid or incompatible with format".into());
        }
        match &self.selector {
            LakehouseSelector::SnapshotId { id }
                if id.parse::<u64>().ok().is_none_or(|n| n.to_string() != *id) =>
            {
                return Err(
                    "snapshot ID must be an exact canonical unsigned decimal string".into(),
                );
            }
            LakehouseSelector::Tag { name } if !text(name) => {
                return Err("tag must be a nonempty identifier".into());
            }
            _ => {}
        }
        let l = &self.limits;
        if !(1..=268435456).contains(&l.max_metadata_bytes)
            || !(1..=10000000).contains(&l.max_metadata_entries)
            || !(1..=4096).contains(&l.max_splits)
            || !(1..=256).contains(&l.max_open_requests)
            || !(1..=1073741824).contains(&l.max_delete_state_bytes)
            || !(1..=1073741824).contains(&l.max_merge_state_bytes)
            || !(1..=9007199254740991).contains(&l.max_scratch_bytes)
        {
            return Err("lakehouse read limits are outside supported bounds".into());
        }
        Ok(())
    }
}
impl CatalogConnectionSpec {
    pub fn validate(&self) -> Result<(), String> {
        let authority = self
            .endpoint
            .strip_prefix("https://")
            .and_then(|s| s.split('/').next())
            .unwrap_or_default();
        if authority.is_empty()
            || self.endpoint.len() > 8192
            || self.endpoint.contains(['@', '?', '#', '\\'])
            || self
                .endpoint
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || self.allowed_namespaces.is_empty()
            || self.allowed_namespaces.len() > 1024
            || self.allowed_namespaces.iter().any(|ns| {
                ns.is_empty()
                    || ns.len() > 32
                    || ns
                        .iter()
                        .any(|s| s.is_empty() || s.len() > 1024 || s.chars().any(char::is_control))
            })
        {
            return Err(
                "catalog requires a verified HTTPS endpoint and explicit namespace scope".into(),
            );
        }
        if let CatalogAuth::BearerSecret { secret_ref } = &self.auth
            && (secret_ref.name.is_empty()
                || secret_ref.key.is_empty()
                || secret_ref.name.len() > 253
                || secret_ref.key.len() > 253)
        {
            return Err(
                "catalog bearer authentication requires a namespace-local Secret name and key"
                    .into(),
            );
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors_and_catalog_formats_are_checked() {
        let mut source: LakehouseTableSource = serde_json::from_value(serde_json::json!({"format":"Iceberg", "source":{"type":"MetadataFile","metadataLocation":"s3://bucket/prefix/metadata.json"}})).unwrap();
        assert!(source.validate().is_ok());
        source.selector = LakehouseSelector::SnapshotId {
            id: "9223372036854775807".into(),
        };
        assert!(source.validate().is_ok());
        source.selector = LakehouseSelector::SnapshotId { id: "01".into() };
        assert!(source.validate().is_err());
        source.selector = LakehouseSelector::Current;
        source.format = LakehouseFormat::Paimon;
        assert!(source.validate().is_err());
    }
    #[test]
    fn catalog_has_explicit_local_credentials_and_scope() {
        let mut catalog: CatalogConnectionSpec = serde_json::from_value(serde_json::json!({"endpoint":"https://catalog.example/api", "allowedNamespaces":[["analytics"]]})).unwrap();
        assert!(catalog.validate().is_ok());
        for endpoint in [
            "http://catalog.example",
            "https://user:password@catalog.example",
            "https://catalog.example?token=hidden",
            "https://",
        ] {
            catalog.endpoint = endpoint.into();
            assert!(catalog.validate().is_err());
        }
        assert!(
            serde_json::from_value::<CatalogAuth>(
                serde_json::json!({"type":"BearerSecret", "token":"inline"})
            )
            .is_err()
        );
    }
}

// Kubernetes structural unions: wire enums remain strict Serde tagged unions.
#[allow(dead_code)]
#[derive(KubeSchema, Serialize)]
#[serde(rename_all = "camelCase")]
#[x_kube(
    validation = "(self.type == 'Current' && !has(self.id) && !has(self.name)) || (self.type == 'SnapshotId' && has(self.id) && self.id.matches('^(0|[1-9][0-9]{0,19})$') && !has(self.name)) || (self.type == 'Tag' && has(self.name) && self.name != '' && !has(self.id))"
)]
struct LakehouseSelectorSchema {
    #[serde(rename = "type")]
    type_: SelectorType,
    id: Option<String>,
    name: Option<String>,
}
#[allow(dead_code)]
#[derive(JsonSchema, Serialize)]
enum SelectorType {
    Current,
    SnapshotId,
    Tag,
}
#[allow(dead_code)]
#[derive(KubeSchema, Serialize)]
#[serde(rename_all = "camelCase")]
#[x_kube(
    validation = "(self.type == 'MetadataFile' && has(self.metadataLocation) && self.metadataLocation != '' && !has(self.warehouse) && !has(self.catalogRef) && !has(self.namespace) && !has(self.table)) || (self.type == 'Warehouse' && has(self.warehouse) && self.warehouse != '' && has(self.namespace) && self.namespace.size() > 0 && has(self.table) && self.table != '' && !has(self.catalogRef) && !has(self.metadataLocation)) || (self.type == 'RestCatalog' && has(self.catalogRef) && has(self.namespace) && self.namespace.size() > 0 && has(self.table) && self.table != '' && !has(self.warehouse) && !has(self.metadataLocation))"
)]
struct LakehouseSourceSchema {
    #[serde(rename = "type")]
    type_: SourceType,
    metadata_location: Option<String>,
    warehouse: Option<String>,
    catalog_ref: Option<LocalObjectReference>,
    namespace: Option<Vec<String>>,
    table: Option<String>,
}
#[allow(dead_code)]
#[derive(JsonSchema, Serialize)]
enum SourceType {
    MetadataFile,
    Warehouse,
    RestCatalog,
}
#[allow(dead_code)]
#[derive(KubeSchema, Serialize)]
#[serde(rename_all = "camelCase")]
#[x_kube(
    validation = "(self.type == 'None' && !has(self.secretRef)) || (self.type == 'BearerSecret' && has(self.secretRef) && self.secretRef.name != '' && self.secretRef.key != '')"
)]
struct CatalogAuthSchema {
    #[serde(rename = "type")]
    type_: CatalogAuthType,
    secret_ref: Option<CatalogSecretReference>,
}
#[allow(dead_code)]
#[derive(JsonSchema, Serialize)]
enum CatalogAuthType {
    None,
    BearerSecret,
}
