//! Opt-in contract tests against a disposable namespace. No workload is started.
use crate::{
    activity,
    kubernetes::{Kind, Kubernetes, api},
    proto::prokrust::api::v1alpha1::*,
    snapshot_build,
};
use connectrpc::ErrorCode;
use k8s_openapi::api::{
    authentication::v1::{TokenRequest, TokenRequestSpec},
    core::v1::ServiceAccount,
    rbac::v1::{Role, RoleBinding},
};
use kube::{
    Api, Client, Config,
    api::{DeleteParams, Patch, PatchParams, PostParams},
    config::KubeConfigOptions,
    core::DynamicObject,
};
use serde_json::json;

#[tokio::test]
#[ignore = "requires PROKRUST_TEST_CONTEXT and a disposable PROKRUST_TEST_NAMESPACE"]
async fn snapshot_commands_enforce_real_rbac_identity_schema_and_read_only_activity() {
    let namespace =
        std::env::var("PROKRUST_TEST_NAMESPACE").expect("disposable namespace required");
    assert!(
        namespace.starts_with("prokrust-inbox-"),
        "test namespace must be isolated"
    );
    let context = std::env::var("PROKRUST_TEST_CONTEXT").expect("explicit context required");
    let config = Config::from_kubeconfig(&KubeConfigOptions {
        context: Some(context),
        ..Default::default()
    })
    .await
    .unwrap();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let admin = Client::try_from(config.clone()).unwrap();
    let identity = format!("api-check-{}", std::process::id());
    let sa: Api<ServiceAccount> = Api::namespaced(admin.clone(), &namespace);
    sa.create(
        &PostParams::default(),
        &serde_json::from_value(json!({"metadata":{"name":identity}})).unwrap(),
    )
    .await
    .unwrap();
    let roles: Api<Role> = Api::namespaced(admin.clone(), &namespace);
    roles.create(&PostParams::default(),&serde_json::from_value(json!({"metadata":{"name":identity},"rules":[{"apiGroups":["data.prokrust.ai"],"resources":["tablesnapshots"],"verbs":["get","list"]},{"apiGroups":["data.prokrust.ai"],"resources":["snapshotbuilds"],"verbs":["get","list","create","patch"]}]})).unwrap()).await.unwrap();
    let bindings: Api<RoleBinding> = Api::namespaced(admin.clone(), &namespace);
    bindings.create(&PostParams::default(),&serde_json::from_value(json!({"metadata":{"name":identity},"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":identity},"subjects":[{"kind":"ServiceAccount","namespace":namespace,"name":identity}]})).unwrap()).await.unwrap();
    let token = sa
        .create_token_request(
            &identity,
            &PostParams::default(),
            &TokenRequest {
                spec: Some(TokenRequestSpec {
                    expiration_seconds: Some(600),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .status
        .unwrap()
        .token
        .unwrap();
    let state = Kubernetes::new(config);
    let caller = state.client_with_bearer(&token).unwrap();
    let snapshots = api(admin.clone(), &namespace, Kind::TableSnapshot);
    let digest = format!("sha256:{}", "a".repeat(64));
    let target:DynamicObject=serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","metadata":{"namespace":namespace,"name":identity},"spec":{"data":{"tableRef":{"name":"fixture-table","uid":"fixture-table-uid","generation":1,"semanticDigest":digest},"expectedTableDigest":digest,"source":{"mode":"ResolveCurrent"},"coverage":{"completeThrough":"2026-10-28T00:00:00.000000000Z"}}}})).unwrap();
    let target = snapshots
        .create(&PostParams::default(), &target)
        .await
        .unwrap();
    let uid = target.metadata.uid.clone().unwrap();
    let request = RetrySnapshotRequest {
        namespace: namespace.clone(),
        kind: "TableSnapshot".into(),
        name: identity.clone(),
        uid: uid.clone(),
        request_id: "live-request-123".into(),
        ..Default::default()
    };
    // Retry requires an exact failed attempt whose cleanup has completed.
    assert_eq!(
        snapshot_build::retry(&state, caller.clone(), request.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::FailedPrecondition
    );
    let builds = api(admin.clone(), &namespace, Kind::SnapshotBuild);
    let prior_name = format!("{identity}-first");
    let prior: DynamicObject = serde_json::from_value(json!({
        "apiVersion": "data.prokrust.ai/v1beta1",
        "kind": "SnapshotBuild",
        "metadata": {"namespace": namespace, "name": prior_name},
        "spec": {"request": {
            "requestId": "live-first-attempt",
            "snapshotRef": {"kind": request.kind, "name": identity, "uid": uid},
            "dataRequestDigest": snapshot_build::data_request_digest(&target).unwrap(),
            "ordinal": 1
        }}
    }))
    .unwrap();
    let prior = builds.create(&PostParams::default(), &prior).await.unwrap();
    builds
        .patch_status(
            &prior_name,
            &PatchParams::default(),
            &Patch::Merge(json!({"status": {
                "phase": "Failed",
                "cleanup": "Clean",
                "observedGeneration": prior.metadata.generation.unwrap()
            }})),
        )
        .await
        .unwrap();
    snapshots.patch_status(
        &identity,
        &PatchParams::default(),
        &Patch::Merge(json!({"status": {
            "phase": "Failed",
            "observedGeneration": target.metadata.generation.unwrap(),
            "lastAttemptOrdinal": 1,
            "lastBuildRef": {"name": prior_name, "uid": prior.metadata.uid.unwrap(), "ordinal": 1}
        }})),
    ).await.unwrap();
    let build = snapshot_build::retry(&state, caller.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        snapshot_build::retry(&state, caller.clone(), request.clone())
            .await
            .unwrap()
            .uid,
        build.uid
    );
    let mut replaced = request;
    replaced.uid = "replaced-uid".into();
    assert_eq!(
        snapshot_build::retry(&state, caller.clone(), replaced)
            .await
            .unwrap_err()
            .code,
        ErrorCode::FailedPrecondition
    );
    assert_eq!(
        builds.get(&build.name).await.unwrap().data["spec"]["request"]["ordinal"],
        2
    );
    let immutable = builds
        .patch(
            &build.name,
            &PatchParams::default(),
            &Patch::Merge(json!({"spec":{"request":{"ordinal":3}}})),
        )
        .await
        .unwrap_err();
    assert!(matches!(immutable,kube::Error::Api(ref e) if e.code==422));
    let before = builds
        .get(&build.name)
        .await
        .unwrap()
        .metadata
        .resource_version;
    let activities = activity::list(
        caller.clone(),
        ListActivitiesRequest {
            namespace: namespace.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        activities
            .roots
            .iter()
            .any(|r| r.unavailable_reason == "Forbidden")
    );
    assert!(
        activities
            .roots
            .iter()
            .any(|r| r.resource_ref.as_option().is_some_and(|r| r.uid == uid))
    );
    assert_eq!(
        before,
        builds
            .get(&build.name)
            .await
            .unwrap()
            .metadata
            .resource_version
    );
    let forbidden = api(caller.clone(), &namespace, Kind::SnapshotBuild)
        .patch_status(
            &build.name,
            &PatchParams::default(),
            &Patch::Merge(json!({"status":{"phase":"Succeeded"}})),
        )
        .await
        .unwrap_err();
    assert!(matches!(forbidden,kube::Error::Api(ref e) if e.code==403));
    builds
        .patch_status(
            &build.name,
            &PatchParams::default(),
            &Patch::Merge(json!({"status":{"phase":"Committing","observedGeneration":1}})),
        )
        .await
        .unwrap();
    let cancellation = snapshot_build::cancel(
        caller.clone(),
        CancelResourceRequest {
            namespace: namespace.clone(),
            name: build.name.clone(),
            uid: build.uid.clone(),
            resource_version: builds
                .get(&build.name)
                .await
                .unwrap()
                .metadata
                .resource_version
                .unwrap(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(cancellation.disposition, CancellationDisposition::TooLate);
    assert_ne!(
        builds.get(&build.name).await.unwrap().data["spec"]["control"]["cancelRequested"],
        true
    );
    roles
        .patch(
            &identity,
            &PatchParams::default(),
            &Patch::Merge(json!({"rules":[]})),
        )
        .await
        .unwrap();
    assert_eq!(
        snapshot_build::cancel(
            caller,
            CancelResourceRequest {
                namespace: namespace.clone(),
                name: build.name.clone(),
                uid: build.uid,
                ..Default::default()
            }
        )
        .await
        .unwrap_err()
        .code,
        ErrorCode::PermissionDenied
    );
    builds
        .delete(&build.name, &DeleteParams::default())
        .await
        .unwrap();
    builds
        .delete(&prior_name, &DeleteParams::default())
        .await
        .unwrap();
    snapshots
        .delete(&identity, &DeleteParams::default())
        .await
        .unwrap();
    bindings
        .delete(&identity, &DeleteParams::default())
        .await
        .unwrap();
    roles
        .delete(&identity, &DeleteParams::default())
        .await
        .unwrap();
    sa.delete(&identity, &DeleteParams::default())
        .await
        .unwrap();
}
