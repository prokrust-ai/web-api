//! Installation-owned provider catalog. No resources or remote URLs can register providers.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Api, Client,
    core::{ApiResource, DynamicObject, GroupVersionKind},
};
use serde::{
    Deserialize,
    de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

mod discovery;

const CONFIG_LIMIT: usize = 1024 * 1024;
pub const SELECTOR_LIMIT: usize = 64 * 1024;
const SPEC_LIMIT: usize = 256 * 1024;
const MAX_CATALOG_SCHEMA_BYTES: usize = 1024 * 1024;
const MAX_JSON_DEPTH: usize = 16;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn invalid(message: impl Into<String>) -> ConnectError {
    ConnectError::new(ErrorCode::InvalidArgument, message)
}

pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

pub fn is_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

pub fn canonical(value: &Value) -> Result<Vec<u8>, ConnectError> {
    serde_json_canonicalizer::to_vec(value).map_err(|_| invalid("JSON cannot be canonicalized"))
}

struct StrictJson(usize);

impl<'de> DeserializeSeed<'de> for StrictJson {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        if self.0 > MAX_JSON_DEPTH {
            return Err(D::Error::custom("JSON nesting exceeds 16"));
        }
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StrictJson {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("finite JSON with unique keys and safely representable numbers")
    }

    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Value, E> {
        if value.unsigned_abs() > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe JSON integer; use a string"));
        }
        Ok(value.into())
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Value, E> {
        if value > MAX_SAFE_INTEGER {
            return Err(E::custom("unsafe JSON integer; use a string"));
        }
        Ok(value.into())
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Value, E> {
        if value.fract() == 0.0 && value.abs() > MAX_SAFE_INTEGER as f64 {
            return Err(E::custom("unsafe JSON integer; use a string"));
        }
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(StrictJson(self.0 + 1))? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(A::Error::custom("duplicate JSON object member"));
            }
            values.insert(key, map.next_value_seed(StrictJson(self.0 + 1))?);
        }
        Ok(Value::Object(values))
    }
}

pub fn object(bytes: &[u8], limit: usize) -> Result<Value, ConnectError> {
    if bytes.len() > limit {
        return Err(invalid("JSON object exceeds its size limit"));
    }
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let value = StrictJson(0)
        .deserialize(&mut parser)
        .and_then(|value| parser.end().map(|()| value))
        .map_err(|_| {
            invalid("Expected valid JSON with unique keys, safe numbers and nesting ≤16")
        })?;
    if !value.is_object() {
        return Err(invalid("Expected a JSON object"));
    }
    Ok(value)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallConfig {
    providers: Vec<InstallProvider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallProvider {
    id: String,
    enabled: bool,
    release: String,
    descriptor: FilePin,
    #[serde(default)]
    compatible_descriptors: Vec<FilePin>,
    controller_namespace: String,
    tls_profile: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePin {
    file: PathBuf,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Descriptor {
    format_version: u32,
    provider_id: String,
    release: String,
    provider_major: u32,
    connector_protocol_major: u32,
    connection_kinds: Vec<ConnectionDescriptor>,
    selector_schemas: Vec<SelectorDescriptor>,
    capabilities: BTreeSet<String>,
    runtime_images: Vec<Image>,
    #[serde(default)]
    ui: UiHints,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Image {
    digest: String,
    role: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UiHints {
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConnectionDescriptor {
    api_version: String,
    kind: String,
    plural: String,
    scope: String,
    schema: FilePin,
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SelectorDescriptor {
    schema_version: String,
    file: PathBuf,
    sha256: String,
    default_for_new: bool,
}

#[derive(Clone)]
pub struct Schema {
    pub json: Vec<u8>,
    validator: jsonschema::Validator,
}

impl Schema {
    fn read(directory: &Path, pin: &FilePin) -> Result<Self, ConnectError> {
        if !pin
            .file
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid("Schema file must be relative to the descriptor"));
        }
        let directory = directory.canonicalize().map_err(file_error)?;
        let path = directory
            .join(&pin.file)
            .canonicalize()
            .map_err(file_error)?;
        if !path.starts_with(&directory) {
            return Err(invalid("Schema file escapes its descriptor directory"));
        }
        let json = read_pinned(&path, &pin.sha256, SELECTOR_LIMIT)?;
        let schema = object(&json, SELECTOR_LIMIT)?;
        if schema["type"] != "object" {
            return Err(invalid("Provider schemas must declare an object root"));
        }
        supported_schema(&schema)?;
        let validator = jsonschema::draft202012::new(&schema)
            .map_err(|_| invalid("Invalid provider JSON Schema"))?;
        Ok(Self { json, validator })
    }

    fn validate(&self, json: &[u8], limit: usize) -> Result<Value, ConnectError> {
        let config = object(json, limit)?;
        self.validator.validate(&config).map_err(|e| {
            // Validation errors can include user-supplied credentials or data values.
            invalid(format!(
                "Configuration does not match schema at {}",
                e.instance_path()
            ))
        })?;
        Ok(config)
    }
}

fn supported_schema(schema: &Value) -> Result<(), ConnectError> {
    if schema.is_boolean() {
        return Ok(());
    }
    let fields = schema
        .as_object()
        .ok_or_else(|| invalid("Invalid schema node"))?;
    for (name, value) in fields {
        match name.as_str() {
            "$schema" if value == "https://json-schema.org/draft/2020-12/schema" => (),
            "$ref" if value.as_str().is_some_and(|s| s.starts_with("#/$defs/")) => (),
            "title" | "description" | "type" | "required" | "enum" | "const" | "default"
            | "minItems" | "maxItems" | "minLength" | "maxLength" | "pattern" | "minimum"
            | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "minProperties"
            | "maxProperties" | "uniqueItems" | "dependentRequired" => (),
            "properties" | "$defs" => {
                for node in value
                    .as_object()
                    .ok_or_else(|| invalid("Invalid schema properties"))?
                    .values()
                {
                    supported_schema(node)?;
                }
            }
            "additionalProperties" | "items" | "not" | "if" | "then" | "else" => {
                supported_schema(value)?;
            }
            "oneOf" => {
                let variants = value
                    .as_array()
                    .ok_or_else(|| invalid("Invalid schema oneOf"))?;
                if variants.len() > 16 {
                    return Err(invalid("Too many oneOf alternatives"));
                }
                for node in variants {
                    supported_schema(node)?;
                }
            }
            _ => {
                return Err(invalid(format!(
                    "Unsupported provider schema keyword {name}"
                )));
            }
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct ConnectionKind {
    pub resource: ApiResource,
    pub schema: Schema,
    pub display_name: String,
}

impl ConnectionKind {
    pub fn validate(&self, config: &[u8]) -> Result<Value, ConnectError> {
        self.schema.validate(config, SPEC_LIMIT)
    }

    /// Resolve the exact namespaced GVK mapping before constructing a request.
    pub async fn api(
        &self,
        discovery: &Client,
        caller: Client,
        namespace: &str,
    ) -> Result<Api<DynamicObject>, ConnectError> {
        let resource = &self.resource;
        let discovered = discovery
            .list_api_group_resources(&resource.api_version)
            .await
            .map_err(|_| {
                ConnectError::new(
                    ErrorCode::Unavailable,
                    "Connection API discovery is unavailable",
                )
            })?;
        if discovered.group_version != resource.api_version
            || !discovered.resources.iter().any(|actual| {
                actual.name == resource.plural && actual.kind == resource.kind && actual.namespaced
            })
        {
            return Err(ConnectError::new(
                ErrorCode::FailedPrecondition,
                "Installed connection kind does not match Kubernetes discovery",
            ));
        }
        Ok(Api::namespaced_with(caller, namespace, resource))
    }
}

#[derive(Clone)]
pub struct SelectorSchema {
    pub version: String,
    pub default_for_new: bool,
    pub schema: Schema,
}

#[derive(Clone)]
pub struct RuntimeRelease {
    pub descriptor_digest: String,
    pub images: BTreeSet<String>,
    pub capabilities: BTreeSet<String>,
    pub selectors: BTreeSet<String>,
}

#[derive(Clone)]
pub struct Provider {
    pub id: String,
    pub release: String,
    pub major: u32,
    pub protocol_major: u32,
    pub enabled: bool,
    pub tls_profile: String,
    pub display_name: String,
    pub connections: Vec<ConnectionKind>,
    pub selectors: Vec<SelectorSchema>,
    pub releases: BTreeMap<String, RuntimeRelease>,
}

impl Provider {
    pub fn selector(&self, version: &str, input: &[u8]) -> Result<Vec<u8>, ConnectError> {
        let selector = self
            .selectors
            .iter()
            .find(|s| s.version == version)
            .ok_or_else(|| invalid("Unknown selector schema version"))?;
        let config = selector.schema.validate(input, SELECTOR_LIMIT)?;
        let normalized = canonical(&config)?;
        if normalized.len() > SELECTOR_LIMIT {
            return Err(invalid("Canonical selector exceeds 64 KiB"));
        }
        Ok(normalized)
    }

    pub fn supports(&self, releases: &[&str], action: &str, version: Option<&str>) -> bool {
        !releases.is_empty()
            && releases.iter().all(|release| {
                self.releases.get(*release).is_some_and(|r| {
                    r.capabilities.contains(action)
                        && version.is_none_or(|version| r.selectors.contains(version))
                })
            })
    }
}

#[derive(Default, Clone)]
pub struct Registry {
    pub providers: Vec<Provider>,
}

/// A parsed legacy installation file or a set of kubelet-projected provider volumes.
pub struct RegistrySource(RegistryLocation);

enum RegistryLocation {
    Fixed(Arc<Registry>),
    Mounts { root: PathBuf, namespace: String },
}

impl RegistrySource {
    pub fn from_env() -> Result<Self, ConnectError> {
        let location = match std::env::var_os("PROKRUST_CONNECTOR_CONFIG").map(PathBuf::from) {
            Some(root) if root.is_dir() => {
                let namespace = std::env::var("PROKRUST_SYSTEM_NAMESPACE")
                    .ok()
                    .filter(|ns| dns_label(ns))
                    .ok_or_else(|| invalid("Discovery requires the installation namespace"))?;
                RegistryLocation::Mounts { root, namespace }
            }
            Some(file) => RegistryLocation::Fixed(Arc::new(Registry::read(&file)?)),
            None => RegistryLocation::Fixed(Arc::default()),
        };
        Ok(Self(location))
    }

    pub fn current(&self) -> Result<Arc<Registry>, ConnectError> {
        match &self.0 {
            RegistryLocation::Fixed(value) => Ok(Arc::clone(value)),
            RegistryLocation::Mounts { root, namespace } => discovery::snapshot(root, namespace),
        }
    }
}

impl Registry {
    pub fn from_env() -> Result<Self, ConnectError> {
        let current = RegistrySource::from_env()?.current()?;
        Ok(Arc::unwrap_or_clone(current))
    }

    pub fn read(path: &Path) -> Result<Self, ConnectError> {
        let value = object(&read_file(path, CONFIG_LIMIT)?, CONFIG_LIMIT)?;
        let config: InstallConfig = serde_json::from_value(value)
            .map_err(|_| invalid("Invalid connector installation configuration"))?;
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        Self::load(directory, config)
    }

    fn load(directory: &Path, config: InstallConfig) -> Result<Self, ConnectError> {
        let mut ids = BTreeSet::new();
        let mut gvks = BTreeSet::new();
        let mut providers = Vec::new();
        let mut schema_bytes = 0usize;
        if config.providers.len() > 64 {
            return Err(invalid("Too many installed providers"));
        }
        for config in config.providers {
            if !ids.insert(config.id.clone())
                || !provider_id(&config.id)
                || !dns_label(&config.controller_namespace)
                || !dns_label(&config.tls_profile)
            {
                return Err(invalid(
                    "Invalid or duplicate provider installation identity",
                ));
            }
            let (descriptor, descriptor_path) = descriptor(directory, &config.descriptor)?;
            if descriptor.provider_id != config.id || descriptor.release != config.release {
                return Err(invalid(
                    "Provider descriptor differs from the installation pin",
                ));
            }
            let primary = runtime_release(&descriptor, config.descriptor.sha256)?;
            let mut releases = BTreeMap::from([(descriptor.release.clone(), primary)]);
            if config.compatible_descriptors.len() > 8 {
                return Err(invalid("Too many compatible provider releases"));
            }
            for pin in config.compatible_descriptors {
                let (previous, _) = self::descriptor(directory, &pin)?;
                if previous.provider_id != descriptor.provider_id
                    || previous.provider_major != descriptor.provider_major
                    || previous.connector_protocol_major != descriptor.connector_protocol_major
                    || releases.contains_key(&previous.release)
                {
                    return Err(invalid(
                        "Compatible provider release has an inconsistent identity",
                    ));
                }
                for old in &previous.selector_schemas {
                    if descriptor
                        .selector_schemas
                        .iter()
                        .find(|new| new.schema_version == old.schema_version)
                        .is_none_or(|new| new.sha256 != old.sha256)
                    {
                        return Err(invalid(
                            "Compatible releases must retain immutable selector schemas",
                        ));
                    }
                }
                releases.insert(
                    previous.release.clone(),
                    runtime_release(&previous, pin.sha256)?,
                );
            }
            let descriptor_dir = descriptor_path.parent().unwrap_or(directory);
            let mut connections = Vec::new();
            if descriptor.connection_kinds.len() > 16 || descriptor.selector_schemas.len() > 16 {
                return Err(invalid(
                    "Provider declares too many connection kinds or selector schemas",
                ));
            }
            for c in descriptor.connection_kinds {
                let (group, version) = c
                    .api_version
                    .split_once('/')
                    .ok_or_else(|| invalid("Connection API must use an explicit group/version"))?;
                if c.scope != "Namespaced"
                    || !dns_name(group)
                    || group == "ml.prokrust.ai"
                    || !dns_label(version)
                    || !dns_label(&c.plural)
                    || !kind_name(&c.kind)
                    || !gvks.insert((c.api_version.clone(), c.kind.clone()))
                {
                    return Err(invalid("Invalid or duplicate namespaced connection kind"));
                }
                let resource = ApiResource::from_gvk_with_plural(
                    &GroupVersionKind::gvk(group, version, &c.kind),
                    &c.plural,
                );
                let schema = Schema::read(descriptor_dir, &c.schema)?;
                schema_bytes = schema_bytes.saturating_add(schema.json.len());
                connections.push(ConnectionKind {
                    resource,
                    schema,
                    display_name: c.display_name,
                });
            }
            let mut selectors = Vec::new();
            for s in descriptor.selector_schemas {
                if !dns_label(&s.schema_version)
                    || selectors
                        .iter()
                        .any(|previous: &SelectorSchema| previous.version == s.schema_version)
                {
                    return Err(invalid("Invalid or duplicate selector schema version"));
                }
                let schema = Schema::read(
                    descriptor_dir,
                    &FilePin {
                        file: s.file,
                        sha256: s.sha256,
                    },
                )?;
                schema_bytes = schema_bytes.saturating_add(schema.json.len());
                selectors.push(SelectorSchema {
                    version: s.schema_version,
                    default_for_new: s.default_for_new,
                    schema,
                });
            }
            if schema_bytes > MAX_CATALOG_SCHEMA_BYTES {
                return Err(invalid(
                    "Installation provider catalog exceeds its aggregate schema limit",
                ));
            }
            if connections.is_empty()
                || connections.len() > 16
                || selectors.len() > 16
                || selectors.iter().filter(|s| s.default_for_new).count() != 1
            {
                return Err(invalid(
                    "Provider must declare connection kinds and one default selector",
                ));
            }
            providers.push(Provider {
                id: config.id,
                release: config.release,
                major: descriptor.provider_major,
                protocol_major: descriptor.connector_protocol_major,
                enabled: config.enabled,
                tls_profile: config.tls_profile,
                display_name: descriptor.ui.display_name,
                connections,
                selectors,
                releases,
            });
        }
        Ok(Self { providers })
    }

    pub fn lookup(
        &self,
        api_version: &str,
        kind: &str,
    ) -> Result<(&Provider, &ConnectionKind), ConnectError> {
        self.providers
            .iter()
            .find_map(|provider| {
                provider
                    .connections
                    .iter()
                    .find(|entry| {
                        entry.resource.api_version == api_version && entry.resource.kind == kind
                    })
                    .map(|entry| (provider, entry))
            })
            .ok_or_else(|| {
                ConnectError::new(ErrorCode::NotFound, "Connection type is not installed")
            })
    }
}

fn descriptor(directory: &Path, pin: &FilePin) -> Result<(Descriptor, PathBuf), ConnectError> {
    let path = directory.join(&pin.file);
    let bytes = read_pinned(&path, &pin.sha256, SELECTOR_LIMIT)?;
    let value = object(&bytes, SELECTOR_LIMIT)?;
    let descriptor: Descriptor =
        serde_json::from_value(value).map_err(|_| invalid("Invalid provider descriptor"))?;
    let release = semver::Version::parse(&descriptor.release)
        .map_err(|_| invalid("Provider release must be SemVer"))?;
    if descriptor.format_version != 1
        || descriptor.connector_protocol_major != 1
        || release.major != u64::from(descriptor.provider_major)
    {
        return Err(invalid("Unsupported provider format, protocol or major"));
    }
    Ok((descriptor, path))
}

fn runtime_release(
    descriptor: &Descriptor,
    descriptor_digest: String,
) -> Result<RuntimeRelease, ConnectError> {
    let mut images = BTreeSet::new();
    for image in &descriptor.runtime_images {
        if !is_digest(&image.digest) || !matches!(image.role.as_str(), "runtime" | "controller") {
            return Err(invalid("Invalid provider image digest or role"));
        }
        if image.role == "runtime" {
            images.insert(image.digest.clone());
        }
    }
    if images.is_empty() {
        return Err(invalid(
            "Provider descriptor requires a runtime image digest",
        ));
    }
    if descriptor
        .capabilities
        .iter()
        .any(|capability| !dns_label(capability))
    {
        return Err(invalid("Invalid provider capability"));
    }
    Ok(RuntimeRelease {
        descriptor_digest,
        images,
        capabilities: descriptor.capabilities.clone(),
        selectors: descriptor
            .selector_schemas
            .iter()
            .map(|s| s.schema_version.clone())
            .collect(),
    })
}

pub fn dns_label(s: &str) -> bool {
    let bytes = s.as_bytes();
    let alphanumeric = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    bytes.len() <= 63
        && bytes.first().is_some_and(alphanumeric)
        && bytes.last().is_some_and(alphanumeric)
        && bytes.iter().all(|c| alphanumeric(c) || *c == b'-')
}

fn dns_name(value: &str) -> bool {
    value.len() <= 253 && value.split('.').all(dns_label)
}

fn kind_name(value: &str) -> bool {
    value.len() <= 63
        && value.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && value.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn provider_id(value: &str) -> bool {
    value
        .split_once('/')
        .is_some_and(|(host, name)| host.contains('.') && dns_name(host) && dns_label(name))
}

fn read_pinned(path: &Path, expected: &str, limit: usize) -> Result<Vec<u8>, ConnectError> {
    let bytes = read_file(path, limit)?;
    if digest(&bytes) != expected {
        return Err(invalid("Provider descriptor or schema digest mismatch"));
    }
    Ok(bytes)
}

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, ConnectError> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(file_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(file_error)?;
    if bytes.len() > limit {
        return Err(invalid(
            "Provider configuration file exceeds its size limit",
        ));
    }
    Ok(bytes)
}

fn file_error(_: io::Error) -> ConnectError {
    invalid("Unable to read pinned provider configuration file")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_json_rejects_ambiguous_or_unsafe_inputs() {
        for input in [
            br#"{"a":{"x":1,"x":2}}"#.as_slice(),
            br#"{"x":9007199254740992}"#,
            br#"{"x":-9007199254740992}"#,
            br#"{"x":9.007199254740992e15}"#,
            br#"{"x":1e999}"#,
            br#"{"x":null}{"y":1}"#,
        ] {
            assert!(object(input, 1024).is_err());
        }
        let value = object(br#"{"z":"9007199254740992","a":-0.0}"#, 1024).unwrap();
        assert_eq!(
            canonical(&value).unwrap(),
            br#"{"a":0,"z":"9007199254740992"}"#
        );
    }

    #[test]
    fn descriptor_loads_an_unknown_namespaced_kind_and_checks_pins() {
        use serde_json::json;
        let path =
            std::env::temp_dir().join(format!("prokrust-provider-registry-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let schema = br#"{"type":"object","properties":{"table":{"type":"string"}},"required":["table"],"additionalProperties":false}"#;
        std::fs::write(path.join("schema.json"), schema).unwrap();
        let descriptor = json!({
            "formatVersion":1,"providerId":"example.org/custom","release":"0.1.0","providerMajor":0,
            "connectorProtocolMajor":1,
            "connectionKinds":[{
                "apiVersion":"custom.example.org/v7","kind":"UnfamiliarWarehouse","plural":"customwarehouses",
                "scope":"Namespaced","schema":{"file":"schema.json","sha256":digest(schema)}
            }],
            "selectorSchemas":[{"schemaVersion":"v3","file":"schema.json","sha256":digest(schema),"defaultForNew":true}],
            "capabilities":["inspect"],"runtimeImages":[{"digest":digest(b"runtime"),"role":"runtime"}]
        });
        let descriptor = canonical(&descriptor).unwrap();
        std::fs::write(path.join("descriptor.json"), &descriptor).unwrap();
        let config = json!({"providers":[{
            "id":"example.org/custom","enabled":true,"release":"0.1.0",
            "descriptor":{"file":"descriptor.json","sha256":digest(&descriptor)},
            "controllerNamespace":"system","tlsProfile":"test"
        }]});
        let config_path = path.join("config.json");
        std::fs::write(&config_path, canonical(&config).unwrap()).unwrap();
        let registry = Registry::read(&config_path).unwrap();
        let (provider, kind) = registry
            .lookup("custom.example.org/v7", "UnfamiliarWarehouse")
            .unwrap();
        assert_eq!(kind.resource.plural, "customwarehouses");
        assert!(provider.supports(&["0.1.0"], "inspect", Some("v3")));
        assert!(provider.selector("v3", br#"{"table":"events"}"#).is_ok());
        assert!(provider.selector("v3", b"{}").is_err());
        std::fs::write(path.join("schema.json"), b"{}").unwrap();
        assert!(Registry::read(&config_path).is_err());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn schemas_cannot_fetch_remote_resources() {
        for schema in [
            serde_json::json!({"type":"object","$ref":"https://example.com/schema"}),
            serde_json::json!({"type":"object","$defs":{"nested":{"$id":"https://example.com/schema"}}}),
            serde_json::json!({"type":"object","properties":{"remote":{"format":"custom"}}}),
        ] {
            assert!(supported_schema(&schema).is_err());
        }
        assert!(
            supported_schema(&serde_json::json!({
                "type":"object","$defs":{"local":{"type":"string"}},
                "properties":{"nested":{"$ref":"#/$defs/local"}}
            }))
            .is_ok()
        );
    }

    #[test]
    fn conditional_schemas_preserve_reference_and_nesting_limits() {
        use serde_json::json;

        for keyword in ["not", "if", "then", "else"] {
            for forbidden in [
                json!({"$ref": "https://example.com/schema"}),
                json!({"$defs": {"nested": {"$id": "https://example.com/schema"}}}),
                json!({"properties": {"remote": {"format": "custom"}}}),
            ] {
                let mut schema = json!({"type": "object"});
                schema[keyword] = forbidden;
                assert!(supported_schema(&schema).is_err(), "{keyword}");
            }
        }
        let mut nested = json!(false);
        for _ in 0..=MAX_JSON_DEPTH {
            nested = json!({"not": nested});
        }
        let bytes = serde_json::to_vec(&nested).unwrap();
        assert!(object(&bytes, SELECTOR_LIMIT).is_err());
        assert!(supported_schema(&json!({"oneOf": vec![json!(true); 17]})).is_err());
    }
}
