#![allow(clippy::duplicated_attributes)]

pub mod access;
pub mod common;
pub mod connectors;
pub mod groups;
pub mod ingestion;
pub mod installation;
pub mod lakehouse;
pub mod licensing;
pub mod licensing_status;
mod observations;
pub mod performance_capture;
pub mod placement;
pub mod policy;
pub mod resource_validation;
pub mod resources;
pub mod snapshot_build;
pub mod snapshot_preparation;
pub mod sources;
pub mod study;
pub mod table_profile;

use std::{collections::BTreeMap, fs, io, path::Path};

use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::{
    CustomResourceDefinition, JSONSchemaProps, JSONSchemaPropsOrArray, JSONSchemaPropsOrBool,
};
use kube::CustomResourceExt;

pub use access::*;
pub use common::*;
pub use connectors::*;
pub use groups::*;
pub use ingestion::*;
pub use installation::*;
pub use lakehouse::*;
pub use licensing::*;
pub use licensing_status::*;
pub use performance_capture::*;
pub use placement::*;
pub use policy::*;
pub use resource_validation::*;
pub use resources::*;
pub use snapshot_build::*;
pub use snapshot_preparation::*;
pub use sources::*;
pub use study::*;
pub use table_profile::*;

pub const CRD_COUNT: usize = 19;

pub fn crds() -> Vec<CustomResourceDefinition> {
    let mut crds = vec![
        LicenseActivation::crd(),
        ProkrustAccessBinding::crd(),
        ProkrustPolicy::crd(),
        ArtifactStore::crd(),
        BallistaCluster::crd(),
        Table::crd(),
        TableProfile::crd(),
        PerformanceCapture::crd(),
        TableSnapshot::crd(),
        Graph::crd(),
        GraphSnapshot::crd(),
        SnapshotPreparation::crd(),
        SnapshotBuild::crd(),
        PredictionQuery::crd(),
        TrainingRun::crd(),
        TrainingStudy::crd(),
        Model::crd(),
        PredictionRun::crd(),
        InferenceEndpoint::crd(),
    ];

    for crd in &mut crds {
        crd.metadata.labels = Some(BTreeMap::from([
            ("app.kubernetes.io/name".to_owned(), "prokrust".to_owned()),
            (
                "app.kubernetes.io/part-of".to_owned(),
                "prokrust".to_owned(),
            ),
            (
                "app.kubernetes.io/managed-by".to_owned(),
                "prokrust-crdgen".to_owned(),
            ),
        ]));
        crd.spec.preserve_unknown_fields = Some(false);
        for version in &mut crd.spec.versions {
            let schema = version
                .schema
                .as_mut()
                .expect("generated CRD version must have a schema");
            let root = schema
                .open_api_v3_schema
                .as_mut()
                .expect("generated CRD version must have an OpenAPI schema");
            root.required = Some(
                ["apiVersion", "kind", "metadata", "spec"]
                    .map(str::to_owned)
                    .to_vec(),
            );
            if let Some(properties) = root.properties.as_mut() {
                for (name, property) in properties {
                    if name == "spec"
                        && matches!(
                            crd.spec.names.kind.as_str(),
                            "SnapshotPreparation"
                                | "TrainingRun"
                                | "TrainingStudy"
                                | "PredictionRun"
                                | "InferenceEndpoint"
                        )
                    {
                        preserve_strict_intent_fields(property);
                    }
                    bound_schema(property, Some(name), name == "status");
                }
            }
        }
    }

    crds.sort_by(|left, right| left.metadata.name.cmp(&right.metadata.name));
    crds
}

// Preserve unknown intent fields until fail-closed strict admission has inspected
// them. Explicit typed properties/maps remain structural for server-side apply.
fn preserve_strict_intent_fields(schema: &mut JSONSchemaProps) {
    if schema.type_.as_deref() == Some("object") || schema.properties.is_some() {
        schema.x_kubernetes_preserve_unknown_fields = Some(true);
    }
    if let Some(properties) = schema.properties.as_mut() {
        for child in properties.values_mut() {
            preserve_strict_intent_fields(child);
        }
    }
    if let Some(JSONSchemaPropsOrBool::Schema(child)) = schema.additional_properties.as_mut() {
        preserve_strict_intent_fields(child);
    }
    if let Some(items) = schema.items.as_mut() {
        match items {
            JSONSchemaPropsOrArray::Schema(child) => preserve_strict_intent_fields(child),
            JSONSchemaPropsOrArray::Schemas(children) => {
                for child in children {
                    preserve_strict_intent_fields(child);
                }
            }
        }
    }
    for branches in [&mut schema.all_of, &mut schema.any_of, &mut schema.one_of] {
        if let Some(children) = branches.as_mut() {
            for child in children {
                preserve_strict_intent_fields(child);
            }
        }
    }
}

fn bound_schema(schema: &mut JSONSchemaProps, field_name: Option<&str>, in_status: bool) {
    // Kubernetes resumes pruning at an explicit additionalProperties boundary.
    // A boolean `true` has no child schema, so even a preserved map loses every
    // field inside object-valued entries. These deliberately opaque objects
    // must inherit preservation instead; typed additionalProperties stay intact.
    if schema.x_kubernetes_preserve_unknown_fields == Some(true)
        && matches!(
            schema.additional_properties,
            Some(JSONSchemaPropsOrBool::Bool(true))
        )
    {
        schema.additional_properties = None;
    }

    let normalized = field_name.map(str::to_ascii_lowercase);
    match schema.type_.as_deref() {
        Some("string") => {
            if normalized
                .as_deref()
                .is_some_and(|name| name.contains("digest") || name == "dataidentity")
            {
                schema.max_length = Some(schema.max_length.unwrap_or(71).min(71));
                if schema.pattern.is_none() {
                    schema.pattern = Some("^sha256:[0-9a-f]{64}$".to_owned());
                }
            } else if schema.max_length.is_none() {
                schema.max_length = Some(match normalized.as_deref() {
                    Some("message") => 1_024,
                    Some("code" | "reason") => 128,
                    Some(name) if name.ends_with("uid") => 128,
                    Some(name) if name.ends_with("name") => 253,
                    Some(name) if name.ends_with("uri") => 2_048,
                    _ if in_status => 2_048,
                    _ => 16_384,
                });
            }
        }
        Some("array") if schema.max_items.is_none() => {
            schema.max_items = Some(match normalized.as_deref() {
                Some("conditions") => 8,
                Some("diagnostics") => 12,
                Some("queryattemptids") => 64,
                Some("fanoutbyedge") => 512,
                Some("trials") => 16,
                _ if in_status => 32,
                _ => 256,
            });
        }
        Some("object") if schema.max_properties.is_none() => schema.max_properties = Some(1_024),
        _ => {}
    }

    if let Some(properties) = schema.properties.as_mut() {
        for (name, property) in properties {
            bound_schema(property, Some(name), in_status);
        }
    }

    if let Some(items) = schema.items.as_mut() {
        match items {
            JSONSchemaPropsOrArray::Schema(item) => bound_schema(item, None, in_status),
            JSONSchemaPropsOrArray::Schemas(items) => {
                for item in items {
                    bound_schema(item, None, in_status);
                }
            }
        }
    }

    if let Some(JSONSchemaPropsOrBool::Schema(additional)) = schema.additional_properties.as_mut() {
        bound_schema(additional, None, in_status);
    }
}

pub fn crd_file_name(crd: &CustomResourceDefinition) -> String {
    format!("{}_{}.yaml", crd.spec.group, crd.spec.names.plural)
}

pub fn crd_yaml(crd: &CustomResourceDefinition) -> Result<String, io::Error> {
    let mut value = serde_json::to_value(crd).map_err(io::Error::other)?;
    sort_json(&mut value);
    serde_yaml::to_string(&value).map_err(io::Error::other)
}

fn sort_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                sort_json(item);
            }
        }
        serde_json::Value::Object(map) => {
            let mut entries = std::mem::take(map).into_iter().collect::<Vec<_>>();
            for (_, value) in &mut entries {
                sort_json(value);
            }
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            map.extend(entries);
        }
        _ => {}
    }
}

pub fn write_crds(output: &Path) -> Result<(), io::Error> {
    fs::create_dir_all(output)?;
    for crd in crds() {
        fs::write(output.join(crd_file_name(&crd)), crd_yaml(&crd)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn optional_prediction_output_has_provider_destination_schema() {
        let reference: ConnectionReference =
            serde_json::from_value(json!({"name":"source"})).unwrap();
        assert_eq!(reference.kind, ConnectionKind::S3Connection);
        assert_eq!(
            serde_json::to_value(reference).unwrap(),
            json!({"name":"source"})
        );
        let output: PredictionOutput =
            serde_json::from_value(json!({"format":"Parquet","partitionCount":2})).unwrap();
        assert!(output.destination.is_none());
        assert_eq!(
            serde_json::to_value(output).unwrap(),
            json!({"format":"Parquet","partitionCount":2})
        );
        let connection: GCSConnectionSpec = serde_json::from_value(
            json!({"bucket":"bucket","prefix":"source/","serviceAccountName":"source-reader"}),
        )
        .unwrap();
        assert_eq!(
            connection.service_account_name.as_deref(),
            Some("source-reader")
        );
        assert_eq!(connection.auth, GcpAuth::default());
        let schema = serde_json::to_value(PredictionRun::crd()).unwrap();
        let destination = &schema["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["output"]["properties"]["destination"];
        assert_eq!(
            destination["properties"]["type"]["enum"],
            json!(["S3", "GCS", "BigQuery"])
        );
        assert_eq!(
            destination["x-kubernetes-validations"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    const EXPECTED: [&str; CRD_COUNT] = [
        "platform.prokrust.ai_licenseactivations.yaml",
        "platform.prokrust.ai_prokrustaccessbindings.yaml",
        "platform.prokrust.ai_artifactstores.yaml",
        "platform.prokrust.ai_ballistaclusters.yaml",
        "data.prokrust.ai_graphsnapshots.yaml",
        "data.prokrust.ai_snapshotpreparations.yaml",
        "data.prokrust.ai_snapshotbuilds.yaml",
        "data.prokrust.ai_graphs.yaml",
        "ml.prokrust.ai_inferenceendpoints.yaml",
        "ml.prokrust.ai_models.yaml",
        "ml.prokrust.ai_predictionqueries.yaml",
        "ml.prokrust.ai_predictionruns.yaml",
        "platform.prokrust.ai_prokrustpolicies.yaml",
        "data.prokrust.ai_tables.yaml",
        "data.prokrust.ai_tableprofiles.yaml",
        "platform.prokrust.ai_performancecaptures.yaml",
        "data.prokrust.ai_tablesnapshots.yaml",
        "ml.prokrust.ai_trainingruns.yaml",
        "ml.prokrust.ai_trainingstudies.yaml",
    ];

    #[test]
    fn shipped_resource_groups_exclude_provider_kinds() {
        let generated = crds();
        let counts = generated.iter().fold(BTreeMap::new(), |mut counts, crd| {
            *counts.entry(crd.spec.group.as_str()).or_insert(0) += 1;
            assert_eq!(
                resource_api_version(&crd.spec.names.kind),
                Some(format!("{}/{}", crd.spec.group, crd.spec.versions[0].name).as_str())
            );
            counts
        });
        assert_eq!(
            counts,
            BTreeMap::from([
                ("data.prokrust.ai", 7),
                ("ml.prokrust.ai", 6),
                ("platform.prokrust.ai", 6)
            ])
        );
        for kind in [
            "S3Connection",
            "GCSConnection",
            "BigQueryConnection",
            "CatalogConnection",
        ] {
            assert!(resource_api_version(kind).is_none());
            assert!(!generated.iter().any(|crd| crd.spec.names.kind == kind));
        }
        assert!(resource_api_group("UnknownResource").is_none());
    }

    #[test]
    fn generated_set_is_complete_and_namespaced() {
        let generated = crds();
        assert_eq!(generated.len(), CRD_COUNT);
        let names = generated.iter().map(crd_file_name).collect::<BTreeSet<_>>();
        assert_eq!(names, EXPECTED.map(str::to_owned).into_iter().collect());

        for crd in generated {
            assert_eq!(
                Some(crd.spec.group.as_str()),
                resource_api_group(&crd.spec.names.kind)
            );
            assert_eq!(crd.spec.scope, "Namespaced");
            assert_eq!(crd.spec.preserve_unknown_fields, Some(false));
            assert_eq!(crd.spec.versions.len(), 1);
            let version = &crd.spec.versions[0];
            assert_eq!(version.name, RESOURCE_VERSION);
            assert!(version.served && version.storage);
            assert_eq!(
                version
                    .subresources
                    .as_ref()
                    .and_then(|s| s.status.as_ref())
                    .is_some(),
                crd.spec.names.kind != "ProkrustAccessBinding"
            );
            let required = version
                .schema
                .as_ref()
                .expect("schema")
                .open_api_v3_schema
                .as_ref()
                .expect("OpenAPI schema")
                .required
                .as_ref()
                .expect("required root fields");
            assert_eq!(required, &vec!["apiVersion", "kind", "metadata", "spec"]);

            let value = serde_json::to_value(&crd).expect("serialize CRD");
            assert_eq!(
                value.pointer(
                    "/spec/versions/0/schema/openAPIV3Schema/properties/spec/maxProperties"
                ),
                Some(&Value::from(1_024)),
                "{} spec is not bounded",
                crd.spec.names.kind
            );
        }
    }

    #[test]
    fn immutable_specs_have_transition_rules() {
        let immutable = [
            "ArtifactStore",
            "TableSnapshot",
            "GraphSnapshot",
            "PerformanceCapture",
            "TrainingRun",
            "Model",
            "PredictionRun",
        ];
        for crd in crds() {
            if immutable.contains(&crd.spec.names.kind.as_str()) {
                let value = serde_json::to_value(&crd).expect("serialize CRD");
                let validations = value
                    .pointer("/spec/versions/0/schema/openAPIV3Schema/x-kubernetes-validations")
                    .and_then(Value::as_array)
                    .expect("root CEL validations");
                assert!(
                    validations
                        .iter()
                        .any(|rule| rule["rule"] == "self.spec == oldSelf.spec"),
                    "{} lacks immutable-spec CEL",
                    crd.spec.names.kind
                );
            }
        }
    }

    #[test]
    fn performance_capture_has_bounded_requests_and_immutable_evidence() {
        let crd = crds()
            .into_iter()
            .find(|c| c.spec.names.kind == "PerformanceCapture")
            .unwrap();
        let value = serde_json::to_value(crd).unwrap();
        let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        let spec = &root["properties"]["spec"]["properties"];
        assert_eq!(spec["durationSeconds"]["maximum"], 120.0);
        assert_eq!(spec["sampleRateHz"]["maximum"], 99.0);
        assert!(
            root["x-kubernetes-validations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["rule"]
                    .as_str()
                    .unwrap()
                    .contains("oldSelf.status.artifact"))
        );
    }

    #[test]
    fn ballista_capacity_is_optional_and_only_capacity_is_mutable() {
        let crd = crds()
            .into_iter()
            .find(|c| c.spec.names.kind == "BallistaCluster")
            .unwrap();
        let value = serde_json::to_value(crd).unwrap();
        let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        let spec = &root["properties"]["spec"];
        assert!(
            !spec["required"]
                .as_array()
                .unwrap()
                .contains(&Value::from("capacity"))
        );
        let rule = root["x-kubernetes-validations"][0]["rule"]
            .as_str()
            .unwrap();
        for name in spec["properties"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|name| name.as_str() != "capacity")
        {
            assert!(
                rule.contains(&format!("self.spec.{name} == oldSelf.spec.{name}")),
                "immutable {name}"
            );
        }
        assert!(!rule.contains("self.spec.capacity"));
        let capacity = &spec["properties"]["capacity"]["properties"];
        assert_eq!(capacity["mode"]["default"], "AlwaysOn");
        assert_eq!(capacity["idleTimeoutSeconds"]["default"], 180);
        assert_eq!(
            capacity["mode"]["enum"],
            serde_json::json!(["AlwaysOn", "OnDemand"])
        );
    }

    #[test]
    fn study_execution_is_immutable_and_deletion_intent_is_one_shot() {
        let value = serde_json::to_value(TrainingStudy::crd()).unwrap();
        let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        let rules = root["x-kubernetes-validations"].as_array().unwrap();
        let execution = rules
            .iter()
            .find_map(|r| {
                r["rule"]
                    .as_str()
                    .filter(|s| s.starts_with("self.spec.template"))
            })
            .unwrap();
        let fields = root["properties"]["spec"]["properties"]
            .as_object()
            .unwrap();
        // Every execution field remains immutable; adding a new field requires
        // deliberately extending this guard instead of silently admitting edits.
        for field in fields.keys().filter(|name| name.as_str() != "control") {
            assert!(execution.contains(&format!("self.spec.{field} == oldSelf.spec.{field}")));
        }
        assert!(rules.iter().any(|r| r["rule"] == "!has(oldSelf.spec.control) || (has(self.spec.control) && self.spec.control == oldSelf.spec.control)"));
        let intent =
            &root["properties"]["spec"]["properties"]["control"]["properties"]["deleteChildren"];
        assert_eq!(intent["properties"]["children"]["maxItems"], 16);
        let reservation = &root["properties"]["status"]["properties"]["pendingTrial"];
        assert!(
            reservation["required"]
                .as_array()
                .unwrap()
                .contains(&json!("reservationId"))
        );
    }

    #[test]
    fn study_control_requires_exact_child_references_and_preserves_opaque_resource_versions() {
        let intent = json!({"deleteChildren": {
            "requestId":"delete-request", "studyUid":"study-uid",
            "reviewedResourceVersion":"opaque:revision",
            "children":[{"name":"trial", "uid":"child-uid"}]
        }});
        let parsed: TrainingStudyControl = serde_json::from_value(intent.clone()).unwrap();
        assert_eq!(
            parsed.delete_children.reviewed_resource_version,
            "opaque:revision"
        );
        assert_eq!(serde_json::to_value(parsed).unwrap(), intent);
        let mut missing_uid = intent;
        missing_uid["deleteChildren"]["children"][0]
            .as_object_mut()
            .unwrap()
            .remove("uid");
        assert!(serde_json::from_value::<TrainingStudyControl>(missing_uid).is_err());
        assert!(serde_json::from_value::<TrainingStudyControl>(json!({})).is_err());
    }

    #[test]
    fn product_specs_reject_unknown_fields() {
        let table = json!({
            "connectionRef": {"name": "source"},
            "path": "orders/",
            "format": "Parquet",
            "discovery": {
                "mode": "VersionedPrefix",
                "include": ["**/*.parquet"],
                "exclude": [],
                "readyObjectSuffix": "_READY"
            },
            "columns": [{
                "name": "id",
                "physicalType": "Utf8",
                "semanticType": "Id",
                "feature": false
            }],
            "primaryKey": "id",
            "featureTimePolicy": "Static",
            "unknown": true
        });
        assert!(serde_json::from_value::<TableSpec>(table).is_err());
    }

    #[test]
    fn generic_table_source_is_strict_and_provider_independent() {
        let source = json!({
            "source": {
                "connectionRef": {"apiVersion":"example.org/v1", "kind":"UnknownConnection", "name":"source"},
                "selector": {"schemaVersion":"1", "config":{"dataset":"orders", "nested":{"value":true}}}
            },
            "columns": [{"name":"id", "physicalType":"Utf8", "semanticType":"Id", "feature":false}],
            "primaryKey":"id", "featureTimePolicy":"Static"
        });
        let parsed: TableSpec = serde_json::from_value(source.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), source);
        let mut cross_namespace = source.clone();
        cross_namespace["source"]["connectionRef"]["namespace"] = json!("other");
        assert!(serde_json::from_value::<TableSpec>(cross_namespace).is_err());
        let mut legacy = source;
        legacy["path"] = json!("orders/");
        assert!(serde_json::from_value::<TableSpec>(legacy).is_err());
        let recipe = table_recipe(&parsed).unwrap();
        assert!(recipe.get("source").is_none());
        assert_eq!(recipe["primaryKey"], "id");
    }

    #[test]
    fn training_run_evaluation_mode_preserves_legacy_wire_shape() {
        let legacy = json!({
            "queryRef": {"name": "query"},
            "graphSnapshotSource": {"kind":"GraphSnapshot", "name": "graph", "expected":{"producerUid":"graph-uid", "output":{"uid":"graph-uid", "artifactDigest":format!("sha256:{}", "a".repeat(64)), "dataIdentity":format!("sha256:{}", "b".repeat(64))}}},
            "split": {"type": "HashRatio", "train": 0.7, "validation": 0.2, "test": 0.1},
            "model": {
                "family": "HeteroCountTimeV2", "hiddenDimension": 8, "layers": 2,
                "fanout": [4, 2], "temporalStrategy": "Uniform", "dropout": 0.0,
                "learningRate": 0.001, "batchSize": 2, "maxEpochs": 3,
                "earlyStoppingPatience": 1
            },
            "seed": "42",
            "resources": {"requests": {"cpu": "1", "memory": "2Gi"}}
        });
        let old: TrainingRunSpec = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&old).unwrap(), legacy);
        let mut validation_only = legacy;
        validation_only["evaluationMode"] = json!("ValidationOnly");
        let new: TrainingRunSpec = serde_json::from_value(validation_only.clone()).unwrap();
        assert_eq!(serde_json::to_value(&new).unwrap(), validation_only);

        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "TrainingRun")
            .unwrap();
        let schema = serde_json::to_value(crd).unwrap();
        assert_eq!(schema.pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/evaluationMode/enum"),
            Some(&json!(["Full", "ValidationOnly", null])));
    }

    #[test]
    fn ballista_auth_is_an_explicit_single_backend_credential() {
        let secret = json!({"type":"Secret","secretRef":{"name":"ballista-read-control",
            "accessKeyIdKey":"AWS_ACCESS_KEY_ID","secretAccessKeyKey":"AWS_SECRET_ACCESS_KEY","sessionTokenKey":null}});
        for value in [
            json!({"backend":"S3","s3":secret}),
            json!({"backend":"GCS","gcs":{}}),
        ] {
            let parsed: ArtifactBallistaAuth = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), value);
        }
        for value in [
            json!({"backend":"S3","gcs":{}}),
            json!({"backend":"S3","s3":secret,"gcs":{}}),
            json!({"backend":"GCS","gcs":{},"namespace":"other"}),
        ] {
            assert!(serde_json::from_value::<ArtifactBallistaAuth>(value).is_err());
        }
        let schema = serde_json::to_value(ArtifactStore::crd()).unwrap();
        let spec =
            &schema["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
        assert!(spec["x-kubernetes-validations"].as_array().unwrap().iter().any(|rule|
            rule["rule"] == "!has(self.ballistaAuth) || self.ballistaAuth.backend == self.storage.backend"));
    }

    #[test]
    fn artifact_store_inline_storage_is_exclusive_and_source_free() {
        let s3 = json!({"bucket":"artifacts","prefix":"workspace/","region":"us-east-1",
        "forcePathStyle":true,"tls":{"verify":true},"auth":{"type":"Secret","secretRef":{
            "name":"artifact-secret","accessKeyIdKey":"AWS_ACCESS_KEY_ID","secretAccessKeyKey":"AWS_SECRET_ACCESS_KEY"
        }}});
        let gcs = json!({"bucket":"artifacts","prefix":"workspace/","serviceAccountName":"artifact-probe",
            "auth":{"federation":{"configMapRef":{"name":"artifact-federation"},"configKey":"credentials.json","audience":"artifact-audience"}}});
        let spec = |storage| json!({"storage":storage,"publication":"ManifestLast","retentionPolicy":"Retain"});
        let storage_s3 = spec(json!({"backend":"S3","s3":s3}));
        let parsed: ArtifactStoreSpec = serde_json::from_value(storage_s3.clone()).unwrap();
        assert!(matches!(parsed.storage, ArtifactStorage::S3 { .. }));
        let storage_gcs = spec(json!({"backend":"GCS","gcs":gcs}));
        let parsed: ArtifactStoreSpec = serde_json::from_value(storage_gcs.clone()).unwrap();
        assert!(matches!(parsed.storage, ArtifactStorage::Gcs { .. }));

        let mut mixed = storage_s3.clone();
        mixed["storage"]["gcs"] = gcs.clone();
        let mut big_query = storage_gcs.clone();
        big_query["storage"]["gcs"]["datasets"] = json!(["source-data"]);
        let mut catalog = storage_s3.clone();
        catalog["storage"]["s3"]["allowedNamespaces"] = json!([["source-data"]]);
        let mut namespaced_secret = storage_s3;
        namespaced_secret["storage"]["s3"]["auth"]["secretRef"]["namespace"] = json!("other");
        for invalid in [
            mixed,
            big_query,
            catalog,
            namespaced_secret,
            spec(json!({"backend":"S3","gcs":gcs})),
            spec(json!({"backend":"BigQuery","project":"source-project"})),
            json!({"connectionRef":{"name":"old-source"},"publication":"ManifestLast","retentionPolicy":"Retain"}),
        ] {
            assert!(serde_json::from_value::<ArtifactStoreSpec>(invalid).is_err());
        }

        let schema = serde_json::to_value(ArtifactStore::crd()).unwrap();
        let spec_schema =
            &schema["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
        let storage = &spec_schema["properties"]["storage"];
        assert_eq!(storage["required"], json!(["backend"]));
        assert_eq!(
            storage["properties"]["backend"]["enum"],
            json!(["S3", "GCS"])
        );
        let rules = storage["x-kubernetes-validations"].as_array().unwrap();
        assert!(rules.iter().any(|rule| {
            rule["rule"].as_str().is_some_and(|rule| {
                rule.contains("!has(self.gcs)") && rule.contains("!has(self.s3)")
            })
        }));
        assert!(spec_schema["properties"].get("connectionRef").is_none());
    }

    #[test]
    fn s3_auth_schema_requires_an_explicit_exclusive_provider() {
        let value = serde_json::to_value(ArtifactStore::crd()).expect("serialize CRD");
        let auth = value
            .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/storage/properties/s3/properties/auth")
            .expect("S3 artifact auth schema");

        assert_eq!(
            auth["properties"]["type"]["enum"],
            json!(["Secret", "WorkloadIdentity"])
        );
        assert!(auth["properties"].get("serviceAccountName").is_none());
        assert!(
            !auth["required"]
                .as_array()
                .unwrap()
                .contains(&json!("secretRef"))
        );

        let auth_rules = auth["x-kubernetes-validations"]
            .as_array()
            .expect("S3 auth CEL");
        assert!(auth_rules.iter().any(|entry| {
            entry["rule"]
                .as_str()
                .unwrap_or_default()
                .contains("!has(self.workloadIdentity)")
                && entry["rule"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("!has(self.secretRef)")
        }));

        let secret_ref = &auth["properties"]["secretRef"];
        assert!(
            !secret_ref["required"]
                .as_array()
                .expect("Secret key required fields")
                .contains(&Value::from("sessionTokenKey"))
        );
        let key_rules = secret_ref["x-kubernetes-validations"]
            .as_array()
            .expect("Secret key CEL");
        assert!(key_rules.iter().any(|entry| {
            let rule = entry["rule"].as_str().unwrap_or_default();
            rule.contains("AWS_ACCESS_KEY_ID")
                && rule.contains("AWS_SECRET_ACCESS_KEY")
                && rule.contains("AWS_SESSION_TOKEN")
                && rule.contains("accessKeyId")
                && rule.contains("secretAccessKey")
                && rule.contains("sessionToken")
        }));

        assert_eq!(
            serde_json::from_value::<S3AuthType>(json!("WorkloadIdentity")).unwrap(),
            S3AuthType::WorkloadIdentity
        );
        let identity: S3Auth = serde_json::from_value(json!({"type":"WorkloadIdentity","workloadIdentity":{"provider":"EKSPodIdentity","roleArn":"arn:aws:iam::123456789012:role/data-reader"}})).unwrap();
        assert_eq!(
            identity.workload_identity.unwrap().provider,
            S3WorkloadIdentityProvider::EksPodIdentity
        );
        assert!(serde_json::from_value::<S3Auth>(json!({"type":"WorkloadIdentity","workloadIdentity":{"provider":"Ambient","roleArn":"x"}})).is_err());
    }

    #[test]
    fn policy_connection_auth_requires_explicit_identity_bindings() {
        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "ProkrustPolicy")
            .expect("ProkrustPolicy CRD");
        let value = serde_json::to_value(crd).expect("serialize CRD");
        let auth = value
            .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/authorization/properties/connections/properties/rules/items/properties/auth")
            .expect("policy connection auth schema");
        let rules = auth["x-kubernetes-validations"]
            .as_array()
            .expect("policy connection auth CEL");
        assert!(rules.iter().any(|entry| {
            entry["rule"]
                == "self.secretRefs.size() > 0 || (has(self.workloadIdentityBindings) && self.workloadIdentityBindings.size() > 0)"
        }));
    }

    #[test]
    fn table_schema_exposes_scalar_and_multicategorical_physical_types() {
        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "Table")
            .expect("Table CRD");
        let value = serde_json::to_value(crd).expect("serialize CRD");
        assert_eq!(
            value
                .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/columns/items/properties/physicalType/enum")
                .expect("physical type enum"),
            &json!([
                "Boolean",
                "Int64",
                "Float64",
                "Utf8",
                "TimestampNanosecondUtc",
                "ListBoolean",
                "ListInt64",
                "ListUtf8"
            ])
        );
        for unsupported in ["Int32", "Float32", "LargeUtf8"] {
            assert!(serde_json::from_value::<PhysicalType>(json!(unsupported)).is_err());
        }
    }

    #[test]
    fn table_text_and_delimited_lists_have_distinct_validation_rules() {
        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "Table")
            .unwrap();
        let value = serde_json::to_value(crd).unwrap();
        let rules = value
            .pointer(
                "/spec/versions/0/schema/openAPIV3Schema/properties/spec/x-kubernetes-validations",
            )
            .unwrap()
            .as_array()
            .unwrap();
        let rules: Vec<_> = rules.iter().filter_map(|v| v["rule"].as_str()).collect();
        assert!(
            rules
                .iter()
                .any(|rule| rule.contains("c.semanticType == 'Text' && c.physicalType == 'Utf8'"))
        );
        let delimiter = rules
            .iter()
            .find(|rule| rule.contains("multicategoricalDelimiter"))
            .unwrap();
        assert!(
            delimiter.contains("c.semanticType == 'Multicategorical'")
                && !delimiter.contains("c.semanticType == 'Text'")
        );
        assert!(rules.iter().any(|rule| rule.contains(
            "c.feature && c.semanticType == 'Categorical' && c.physicalType == 'Float64'"
        )));
        assert!(rules.iter().any(|rule| rule.contains("candidateEndTime")
            && rule.contains("c.semanticType == 'Timestamp'")));
    }

    #[test]
    fn prediction_query_override_is_optional_and_typed() {
        let crd = crds()
            .into_iter()
            .find(|c| c.spec.names.kind == "PredictionRun")
            .unwrap();
        let value = serde_json::to_value(crd).unwrap();
        let spec = value
            .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec")
            .unwrap();
        assert!(spec["properties"]["queryRef"].is_object());
        assert_eq!(
            spec["properties"]["population"]["enum"],
            json!(["GeneratedMissing", "AllEligible", null])
        );
        assert!(
            !spec["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "queryRef")
        );
    }

    #[test]
    fn forecast_overrides_are_optional_and_bounded() {
        for (kind, suffix) in [
            ("TrainingRun", ""),
            ("TrainingStudy", "/properties/template"),
        ] {
            let crd = crds()
                .into_iter()
                .find(|c| c.spec.names.kind == kind)
                .unwrap();
            let value = serde_json::to_value(crd).unwrap();
            let spec = value
                .pointer(&format!(
                    "/spec/versions/0/schema/openAPIV3Schema/properties/spec{suffix}"
                ))
                .unwrap();
            assert!(spec["properties"]["forecast"].is_object());
            assert!(
                !spec["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == "forecast")
            );
            assert!(
                spec["x-kubernetes-validations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|rule| rule["rule"].as_str().is_some_and(|s| s
                        .contains("forecastLength")
                        && s.contains("lagTimesteps")))
            );
        }
    }

    #[test]
    fn status_and_digest_fields_have_wire_bounds() {
        for crd in crds() {
            let value = serde_json::to_value(&crd).expect("serialize CRD");
            if let Some(status) =
                value.pointer("/spec/versions/0/schema/openAPIV3Schema/properties/status")
            {
                assert_status_bounds(status, &crd.spec.names.kind);
            }
            assert_digest_patterns(&value, &crd.spec.names.kind);
        }
    }

    fn assert_status_bounds(value: &Value, kind: &str) {
        match value {
            Value::Object(object) => {
                if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                    for (name, property) in properties {
                        if name == "conditions" {
                            assert_eq!(property["maxItems"], 8, "{kind} conditions bound");
                        } else if name == "diagnostics" {
                            assert_eq!(property["maxItems"], 12, "{kind} diagnostics bound");
                        }
                        assert_status_bounds(property, kind);
                    }
                }
                for nested in object.values() {
                    assert_status_bounds(nested, kind);
                }
            }
            Value::Array(values) => {
                for nested in values {
                    assert_status_bounds(nested, kind);
                }
            }
            _ => {}
        }
    }

    fn assert_digest_patterns(value: &Value, kind: &str) {
        match value {
            Value::Object(object) => {
                if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                    for (name, property) in properties {
                        if name.to_ascii_lowercase().contains("digest")
                            && property.get("type").and_then(Value::as_str) == Some("string")
                        {
                            assert_eq!(
                                property.get("pattern").and_then(Value::as_str),
                                Some("^sha256:[0-9a-f]{64}$"),
                                "{kind}.{name} digest pattern"
                            );
                            assert_eq!(property.get("maxLength").and_then(Value::as_u64), Some(71));
                        }
                    }
                }
                for nested in object.values() {
                    assert_digest_patterns(nested, kind);
                }
            }
            Value::Array(values) => {
                for nested in values {
                    assert_digest_patterns(nested, kind);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn status_size_guard_rejects_over_64_kib() {
        assert!(validate_status_size(&vec!["a"; 8]).is_ok());
        assert!(validate_status_size(&vec!["x".repeat(8_192); 9]).is_err());
    }

    #[test]
    fn owned_api_types_cannot_serialize_credential_values() {
        let auth = S3Auth {
            type_: S3AuthType::Secret,
            workload_identity: None,
            secret_ref: Some(SecretAuthReference {
                name: "source-s3".to_owned(),
                access_key_id_key: "AWS_ACCESS_KEY_ID".to_owned(),
                secret_access_key_key: "AWS_SECRET_ACCESS_KEY".to_owned(),
                session_token_key: Some("AWS_SESSION_TOKEN".to_owned()),
            }),
        };
        let serialized = serde_json::to_string(&auth).expect("serialize S3 auth");
        for forbidden in [
            "\"accessKeyId\":",
            "\"secretAccessKey\":",
            "\"sessionToken\":",
            "\"credentialValue\":",
        ] {
            assert!(!serialized.contains(forbidden), "serialized {forbidden}");
        }
        assert!(
            serde_json::from_value::<S3Auth>(json!({
                "type": "Secret",
                "secretRef": {
                    "name": "source-s3",
                    "accessKeyIdKey": "AWS_ACCESS_KEY_ID",
                    "secretAccessKeyKey": "AWS_SECRET_ACCESS_KEY",
                    "accessKeyId": "forbidden"
                }
            }))
            .is_err()
        );
        assert_eq!(
            serde_json::to_value(PredictionTask::MulticlassClassification).unwrap(),
            "MulticlassClassification"
        );
    }

    #[test]
    fn generation_is_deterministic() {
        let first = crds()
            .into_iter()
            .map(|crd| crd_yaml(&crd).expect("serialize CRD"))
            .collect::<Vec<_>>();
        let second = crds()
            .into_iter()
            .map(|crd| crd_yaml(&crd).expect("serialize CRD"))
            .collect::<Vec<_>>();
        assert_eq!(first, second);
    }

    #[test]
    fn training_family_defaults_to_count_time_in_runs_and_studies() {
        let template = json!({
            "queryRef": {"name": "query"},
            "graphSnapshotSource": {"kind":"SnapshotPreparation","name":"prep"},
            "split": {"type":"HashRatio","train":0.7,"validation":0.15,"test":0.15},
            "model": {
                "hiddenDimension":8,"layers":1,"fanout":[4],"temporalStrategy":"Last",
                "dropout":0.0,"learningRate":0.001,"batchSize":2,"maxEpochs":3,
                "earlyStoppingPatience":1
            },
            "resources":{"requests":{"cpu":"1"}}
        });
        let mut run = template.clone();
        run["seed"] = json!("42");
        let study = json!({
            "template":template,"objective":"ValidationLoss","seeds":["42"],
            "grid":{},"maxTrials":1,"maxConcurrentTrials":1
        });
        let run_spec: TrainingRunSpec = serde_json::from_value(run.clone()).unwrap();
        let study_spec: TrainingStudySpec = serde_json::from_value(study.clone()).unwrap();
        assert_eq!(run_spec.model.family, ModelFamily::HeteroCountTimeV2);
        assert_eq!(study_spec.template.model, run_spec.model);

        // Keep the canonical wire representation used by existing controllers and digests.
        for (mut input, output, path) in [
            (run, serde_json::to_value(run_spec).unwrap(), "/model"),
            (
                study,
                serde_json::to_value(study_spec).unwrap(),
                "/template/model",
            ),
        ] {
            input.pointer_mut(path).unwrap()["family"] = json!("HeteroCountTimeV2");
            assert_eq!(input, output);
        }
        for value in [
            json!("HeteroMeanV1"),
            json!("UnsupportedFamily"),
            json!(null),
        ] {
            let mut model = template["model"].clone();
            model["family"] = value;
            assert!(serde_json::from_value::<TrainingModel>(model).is_err());
        }
    }

    #[test]
    fn both_training_crds_default_the_optional_family() {
        let definitions = crds();
        for (kind, path) in [
            ("TrainingRun", "/properties/model"),
            ("TrainingStudy", "/properties/template/properties/model"),
        ] {
            let crd = definitions
                .iter()
                .find(|c| c.spec.names.kind == kind)
                .unwrap();
            let schema = serde_json::to_value(crd).unwrap();
            let spec = schema
                .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec")
                .unwrap();
            let model = spec.pointer(path).unwrap();
            assert!(
                !model["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f == "family"),
                "{kind}"
            );
            let family = &model["properties"]["family"];
            assert_eq!(family["default"], "HeteroCountTimeV2", "{kind}");
            assert_eq!(
                family["enum"],
                json!([
                    "HeteroCountTimeV2",
                    "IndependentTemporalV1",
                    "IndependentTemporalV2"
                ]),
                "{kind}"
            );
        }
    }

    #[test]
    fn training_run_accepts_count_time_model_with_last_sampling() {
        let model: TrainingModel = serde_json::from_value(json!({
            "family": "HeteroCountTimeV2",
            "hiddenDimension": 8,
            "layers": 1,
            "fanout": [4],
            "fanoutByEdge": [{"edgeTypeId": 0, "fanout": [4]}],
            "temporalStrategy": "Last",
            "validationMetric": "Mae",
            "dropout": 0.0,
            "learningRate": 0.001,
            "batchSize": 2,
            "maxEpochs": 3,
            "earlyStoppingPatience": 1
        }))
        .expect("count-time model with Last sampling deserializes");
        assert_eq!(model.family, ModelFamily::HeteroCountTimeV2);
        assert_eq!(model.temporal_strategy, TemporalStrategy::Last);
        assert_eq!(model.validation_metric, Some(ValidationMetric::Mae));
        assert_eq!(model.fanout_by_edge.as_ref().unwrap()[0].edge_type_id, 0);

        let mut base_model = serde_json::to_value(&model).expect("serialize model");
        for field in [
            "validationIntervalSteps",
            "earlyStoppingMinDelta",
            "reportRankingMetrics",
        ] {
            assert!(base_model.get(field).is_none());
        }
        for metric in ["NdcgAtK", "RecallAtK"] {
            let mut configured = base_model.clone();
            configured["validationMetric"] = json!(metric);
            configured["validationIntervalSteps"] = json!(500);
            configured["earlyStoppingMinDelta"] = json!(0.00002);
            configured["reportRankingMetrics"] = json!(false);
            let decoded: TrainingModel = serde_json::from_value(configured.clone()).unwrap();
            assert!(decoded.validation_metric.as_ref().unwrap().is_ranking());
            assert_eq!(serde_json::to_value(decoded).unwrap(), configured);
            let objective = json!(format!("Validation{metric}"));
            let study: StudyObjective = serde_json::from_value(objective.clone()).unwrap();
            assert_eq!(serde_json::to_value(study).unwrap(), objective);
        }
        base_model.as_object_mut().unwrap().remove("fanoutByEdge");
        base_model
            .as_object_mut()
            .unwrap()
            .remove("validationMetric");
        let base_model: TrainingModel =
            serde_json::from_value(base_model).expect("model with default validation");
        assert!(base_model.fanout_by_edge.is_none());
        assert!(base_model.validation_metric.is_none());

        let mut negative_id = serde_json::to_value(&model).expect("serialize model");
        negative_id["fanoutByEdge"][0]["edgeTypeId"] = json!(-1);
        assert!(serde_json::from_value::<TrainingModel>(negative_id).is_err());

        let old_spec = json!({
            "queryRef": {"name": "query"},
            "graphSnapshotSource": {"kind":"GraphSnapshot", "name": "graph", "expected":{"producerUid":"graph-uid", "output":{"uid":"graph-uid", "artifactDigest":format!("sha256:{}", "a".repeat(64)), "dataIdentity":format!("sha256:{}", "b".repeat(64))}}},
            "split": {"type": "HashRatio", "train": 0.7, "validation": 0.15, "test": 0.15},
            "model": model,
            "seed": "42",
            "resources": {"requests": {"cpu": "4"}}
        });
        let decoded: TrainingRunSpec =
            serde_json::from_value(old_spec.clone()).expect("old TrainingRun spec");
        assert_eq!(decoded.cpu_workers, None);
        assert_eq!(serde_json::to_value(&decoded).unwrap(), old_spec);
        let mut parallel_spec = old_spec;
        parallel_spec["cpuWorkers"] = json!(4);
        let decoded: TrainingRunSpec =
            serde_json::from_value(parallel_spec.clone()).expect("parallel TrainingRun spec");
        assert_eq!(decoded.cpu_workers, Some(4));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), parallel_spec);

        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "TrainingRun")
            .expect("TrainingRun CRD");
        let value = serde_json::to_value(crd).expect("serialize CRD");
        assert_eq!(
            value.pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/model/properties/temporalStrategy/enum"),
            Some(&json!(["Uniform", "Last"]))
        );
        assert_eq!(
            value.pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/model/properties/family/enum"),
            Some(&json!(["HeteroCountTimeV2", "IndependentTemporalV1", "IndependentTemporalV2"]))
        );
        let model_schema = value
            .pointer("/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/model")
            .expect("TrainingRun model schema");
        assert_eq!(
            model_schema["properties"]["fanoutByEdge"]["items"]["properties"]["edgeTypeId"]["minimum"],
            json!(0.0)
        );
        assert_eq!(
            model_schema["properties"]["fanoutByEdge"]["maxItems"],
            json!(512)
        );
        assert!(
            !model_schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("fanoutByEdge"))
        );
        assert_eq!(
            model_schema["properties"]["validationMetric"]["enum"],
            json!(["TaskLoss", "Mae", "NdcgAtK", "RecallAtK", null])
        );
        let properties = &model_schema["properties"];
        assert_eq!(properties["validationIntervalSteps"]["minimum"], json!(1.0));
        assert_eq!(properties["earlyStoppingMinDelta"]["minimum"], json!(0.0));
        assert_eq!(properties["reportRankingMetrics"]["type"], json!("boolean"));
        for field in [
            "validationIntervalSteps",
            "earlyStoppingMinDelta",
            "reportRankingMetrics",
        ] {
            assert!(
                !model_schema["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field))
            );
        }
        assert!(
            !model_schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("validationMetric"))
        );
        let spec_schema =
            &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
        assert!(
            !spec_schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("cpuWorkers"))
        );
        assert!(
            spec_schema["x-kubernetes-validations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|rule| rule["rule"]
                    == "!has(self.cpuWorkers) || (self.cpuWorkers >= 1 && self.cpuWorkers <= 64)")
        );
    }

    #[test]
    fn training_study_crd_bounds_cel_iteration() {
        let crd = crds()
            .into_iter()
            .find(|crd| crd.spec.names.kind == "TrainingStudy")
            .expect("TrainingStudy CRD");
        let value = serde_json::to_value(crd).expect("serialize CRD");
        let spec = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"]
            ["properties"];
        assert_eq!(spec["seeds"]["maxItems"], json!(16));
        let grid = &spec["grid"]["properties"];
        assert_eq!(grid["expertPlans"]["maxItems"], json!(16));
        let expert = &grid["expertPlans"]["items"]["properties"];
        for name in [
            "repeatWeight",
            "discoveryWeight",
            "contextWeight",
            "peerWeight",
            "recencyScale",
        ] {
            assert_eq!(expert[name]["default"], json!(1000));
            assert_eq!(expert[name]["maximum"], json!(4000.0));
        }
        assert_eq!(expert["recencyScale"]["minimum"], json!(1.0));
        assert_eq!(grid["samplingPlans"]["maxItems"], json!(16));
        let plan = &grid["samplingPlans"]["items"]["properties"];
        assert_eq!(plan["fanout"]["maxItems"], json!(3));
        assert_eq!(plan["fanoutByEdge"]["maxItems"], json!(16));
    }
}
