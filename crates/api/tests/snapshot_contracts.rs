use kube::CustomResourceExt;
use prokrust_api::*;
use serde_json::json;

#[test]
fn attempts_freeze_request_but_allow_monotonic_cancel_until_commit() {
    let crd = serde_json::to_value(SnapshotBuild::crd()).unwrap();
    let root = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
    let rules = root["x-kubernetes-validations"].to_string();
    assert!(rules.contains("self.spec.request == oldSelf.spec.request"));
    assert!(rules.contains("!oldSelf.spec.control.cancelRequested"));
    assert!(rules.contains("Committing"));
    assert!(!SnapshotBuildPhase::Committing.can_cancel());
    assert!(!SnapshotBuildPhase::Failed.can_cancel());
    assert!(SnapshotBuildPhase::Running.can_cancel());
    let request = json!({"requestId":"request-123", "snapshotRef":{"kind":"TableSnapshot","name":"table","uid":"snapshot-uid"}, "dataRequestDigest":format!("sha256:{}","a".repeat(64)),"ordinal":1});
    let build: SnapshotBuildSpec =
        serde_json::from_value(json!({"request":request,"control":{}})).unwrap();
    assert!(!build.control.cancel_requested);
    assert!(
        serde_json::from_value::<SnapshotBuildSpec>(
            json!({"request":request,"control":{"cancelRequested":false,"retry":true}})
        )
        .is_err()
    );
}

#[test]
fn published_snapshot_has_no_execution_controls_and_publication_cannot_be_replaced() {
    for crd in [TableSnapshot::crd(), GraphSnapshot::crd()] {
        let value = serde_json::to_value(crd).unwrap();
        let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        assert!(
            root["properties"]["spec"]["properties"]
                .get("data")
                .is_some()
        );
        assert!(
            root["properties"]["spec"]["properties"]
                .get("resources")
                .is_none()
        );
        assert!(
            root["properties"]["spec"]["properties"]["data"]["properties"]
                .get("resources")
                .is_none()
        );
        assert!(
            root["properties"]["status"]["properties"]
                .get("workflowRef")
                .is_none()
        );
        assert!(
            root["x-kubernetes-validations"]
                .to_string()
                .contains("self.status.publication == oldSelf.status.publication")
        );
    }
}

#[test]
fn preparation_freezes_explicit_intent_and_persists_single_sequence_command() {
    let crd = serde_json::to_value(SnapshotPreparation::crd()).unwrap();
    let root = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
    let rules = root["x-kubernetes-validations"].to_string();
    assert!(rules.contains("self.spec.graphRef == oldSelf.spec.graphRef"));
    assert!(rules.contains("self.spec.coverage == oldSelf.spec.coverage"));
    assert!(rules.contains("self.spec.tables == oldSelf.spec.tables"));
    assert!(
        root["properties"]["spec"]["properties"]
            .get("plan")
            .is_none()
    );
    assert!(rules.contains("self.spec.control.retry == oldSelf.spec.control.retry"));
    assert!(
        root["properties"]["status"]["properties"]
            .get("progressionRequiresPoll")
            .is_none()
    );
    assert!(
        root["properties"]["status"]["properties"]
            .get("observedCommandSequence")
            .is_some()
    );
    assert!(
        serde_json::from_value::<SnapshotPreparationControl>(json!({"bearerToken":"forbidden"}))
            .is_err()
    );
}

#[test]
fn policy_categories_exclude_dead_controls_and_execution_is_not_data() {
    let crd = serde_json::to_value(ProkrustPolicy::crd()).unwrap();
    let spec = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
    let keys = spec["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect::<Vec<_>>();
    assert_eq!(keys, vec!["admission", "authorization", "execution"]);
    let schema = spec.to_string();
    for removed in [
        "sessionOptions",
        "sourceObjectsMax",
        "stagedBytesMax",
        "diagnosticsMaxItems",
        "diagnosticMessageMaxBytes",
        "statusMaxBytes",
        "orphanScanIntervalSeconds",
        "requeueMaxSeconds",
        "workflowTemplates",
        "workloadIdentityServiceAccounts",
    ] {
        assert!(!schema.contains(removed), "dead policy field {removed}");
    }
    assert!(
        spec["properties"]["admission"]["properties"]["graph"]["properties"]
            .get("shards")
            .is_some()
    );
    assert!(
        spec["properties"]["admission"]["properties"]["prediction"]["properties"]
            .get("outputPartitionsMin")
            .is_some()
    );
}

#[test]
fn every_policy_leaf_has_an_explicit_identity_classification() {
    fn leaves(
        schema: &serde_json::Value,
        path: String,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        if let Some(properties) = schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
        {
            for (name, child) in properties {
                leaves(child, format!("{path}.{name}"), out);
            }
        } else if let Some(child) = schema.get("additionalProperties").filter(|v| v.is_object()) {
            leaves(child, format!("{path}.*"), out);
        } else if let Some(child) = schema.get("items") {
            leaves(child, format!("{path}[]"), out);
        } else {
            out.insert(path);
        }
    }
    let crd = serde_json::to_value(ProkrustPolicy::crd()).unwrap();
    let mut observed = std::collections::BTreeSet::new();
    leaves(
        &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"],
        "spec".into(),
        &mut observed,
    );
    let reviewed: serde_json::Value =
        serde_json::from_str(include_str!("policy-field-classification.json")).unwrap();
    let expected = reviewed.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        observed, expected,
        "new policy leaves require explicit identity/consumer review"
    );
    for value in reviewed.as_object().unwrap().values() {
        assert_eq!(
            value["dataIdentity"], false,
            "data semantics belong to immutable snapshot data"
        );
        assert!(value["role"].as_str().is_some_and(|s| !s.is_empty()));
    }
}

#[test]
fn deferred_sources_need_kind_and_name_and_retain_optional_exact_expectations() {
    for (kind, path) in [
        (
            "TrainingRun",
            "/properties/spec/properties/graphSnapshotSource",
        ),
        (
            "PredictionRun",
            "/properties/spec/properties/graphSnapshotSource",
        ),
        (
            "TrainingStudy",
            "/properties/spec/properties/template/properties/graphSnapshotSource",
        ),
        (
            "InferenceEndpoint",
            "/properties/spec/properties/graphSnapshotSource",
        ),
    ] {
        let crd = crds()
            .into_iter()
            .find(|c| c.spec.names.kind == kind)
            .unwrap();
        let value = serde_json::to_value(crd).unwrap();
        let root = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        let source = root.pointer(path).unwrap();
        let required = source["required"].as_array().unwrap();
        for field in ["kind", "name"] {
            assert!(required.contains(&json!(field)));
        }
        assert!(!required.contains(&json!("expected")));
        assert_eq!(
            source["properties"]["expected"]["properties"]["output"]["x-kubernetes-validations"][0]
                ["rule"],
            "has(self.artifactDigest) == has(self.dataIdentity)"
        );
        assert_eq!(source["x-kubernetes-preserve-unknown-fields"], true);
    }
    assert!(
        serde_json::from_value::<PublishedSnapshotReference>(json!({"name":"same-name"})).is_err()
    );
}
#[test]
fn preparation_preserves_null_and_unknown_intent_until_strict_admission() {
    let crd = crds()
        .into_iter()
        .find(|c| c.spec.names.kind == "SnapshotPreparation")
        .unwrap();
    let value = serde_json::to_value(crd).unwrap();
    let spec = &value["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"];
    assert_eq!(spec["x-kubernetes-preserve-unknown-fields"], true);
    let tables = &spec["properties"]["tables"];
    assert_eq!(tables["x-kubernetes-map-type"], "granular");
    assert_eq!(tables["minProperties"], 1);
    assert_eq!(tables["maxProperties"], 64);
    let choice = &tables["additionalProperties"];
    assert_eq!(choice["x-kubernetes-preserve-unknown-fields"], true);
    assert_eq!(choice["properties"]["snapshotRef"]["nullable"], true);
    assert_eq!(choice["properties"]["snapshotTemplate"]["nullable"], true);
    let rules = choice["x-kubernetes-validations"].to_string();
    assert!(rules.contains("has(self.snapshotRef) != has(self.snapshotTemplate)"));
    assert!(rules.contains("self.snapshotRef != null"));
    assert!(rules.contains("self.snapshotTemplate != null"));
}

#[test]
fn prediction_destinations_require_provider_identity_and_preserve_staging() {
    let value = json!({
        "type": "BigQuery",
        "connectionRef": {"apiVersion": "google.sources.prokrust.ai/v1beta1", "kind": "BigQueryConnection", "name": "warehouse"},
        "stagingConnectionRef": {"apiVersion": "google.sources.prokrust.ai/v1beta1", "kind": "GCSConnection", "name": "staging"},
        "dataset": "results", "table": "predictions", "writeMode": "Append"
    });
    let destination: PredictionDestination = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(destination).unwrap(), value);
    for field in ["apiVersion", "kind", "name"] {
        let mut incomplete = value.clone();
        incomplete["connectionRef"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<PredictionDestination>(incomplete).is_err());
    }
    let mut namespaced = value.clone();
    namespaced["connectionRef"]["namespace"] = json!("other-workspace");
    assert!(serde_json::from_value::<PredictionDestination>(namespaced).is_err());
    let crd = serde_json::to_value(PredictionRun::crd()).unwrap();
    let schema = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["spec"]["properties"]
        ["output"]["properties"]["destination"];
    for field in ["connectionRef", "stagingConnectionRef"] {
        let required = schema["properties"][field]["required"].as_array().unwrap();
        for name in ["apiVersion", "kind", "name"] {
            assert!(required.contains(&json!(name)));
        }
    }
    let rules = schema["x-kubernetes-validations"].to_string();
    assert!(rules.contains("aws.sources.prokrust.ai/v1beta1"));
    assert!(rules.contains("google.sources.prokrust.ai/v1beta1"));
    assert!(rules.contains("!has(self.stagingConnectionRef) || (self.type == 'BigQuery'"));
}

#[test]
fn connector_snapshot_consistency_roundtrips_in_publication_status() {
    let value = json!("ConnectorSnapshot");
    let consistency: SourceConsistency = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(consistency).unwrap(), value);
    let schema = serde_json::to_value(TableSnapshot::crd()).unwrap();
    assert!(schema.to_string().contains("ConnectorSnapshot"));
}
