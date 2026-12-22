use std::time::Duration;

use axum::http::{HeaderValue, header::AUTHORIZATION};
use connectrpc::{ConnectError, ErrorCode, RequestContext, ServiceStream};
use futures::{AsyncBufReadExt, StreamExt};
use k8s_openapi::api::core::v1::{Namespace, Pod};
use kube::{
    Api, Client, Config,
    api::{ListParams, LogParams, Patch, PatchParams, PostParams, WatchEvent, WatchParams},
    config::AuthInfo,
    core::{ApiResource, DynamicObject, GroupVersionKind},
};
use prokrust_api::{EnrollmentPhase, namespace_enrollment};
use serde_json::{Value, json};

use crate::proto::prokrust::api::v1alpha1::{
    CancelResourceRequest, CreateResourceRequest, GetResourceRequest, ListLogTargetsRequest,
    ListLogTargetsResponse, ListResourcesRequest, ListResourcesResponse, LogTarget, Resource,
    StreamLogsRequest, StreamLogsResponse, UpdateResourceRequest, WatchEventType,
    WatchResourceRequest, WatchResourceResponse,
};

const STREAM_LIFETIME: Duration = Duration::from_secs(15 * 60);
const CANCEL_ANNOTATION: &str = "ml.prokrust.ai/cancel";
const OWNER_UID_ANNOTATION: &str = "ml.prokrust.ai/owner-uid";

#[derive(Clone, Copy)]
pub enum Kind {
    ArtifactStore,
    ProkrustPolicy,
    BallistaCluster,
    SnapshotPreparation,
    SnapshotBuild,
    Table,
    TableSnapshot,
    Graph,
    GraphSnapshot,
    PredictionQuery,
    TrainingRun,
    TrainingStudy,
    Model,
    PredictionRun,
    InferenceEndpoint,
}

impl Kind {
    pub(crate) fn resource(self) -> ApiResource {
        let (name, plural) = match self {
            Self::BallistaCluster => ("BallistaCluster", "ballistaclusters"),
            Self::SnapshotBuild => ("SnapshotBuild", "snapshotbuilds"),
            Self::SnapshotPreparation => ("SnapshotPreparation", "snapshotpreparations"),
            Self::ProkrustPolicy => ("ProkrustPolicy", "prokrustpolicies"),
            Self::ArtifactStore => ("ArtifactStore", "artifactstores"),
            Self::Table => ("Table", "tables"),
            Self::TableSnapshot => ("TableSnapshot", "tablesnapshots"),
            Self::Graph => ("Graph", "graphs"),
            Self::GraphSnapshot => ("GraphSnapshot", "graphsnapshots"),
            Self::PredictionQuery => ("PredictionQuery", "predictionqueries"),
            Self::TrainingRun => ("TrainingRun", "trainingruns"),
            Self::TrainingStudy => ("TrainingStudy", "trainingstudies"),
            Self::Model => ("Model", "models"),
            Self::PredictionRun => ("PredictionRun", "predictionruns"),
            Self::InferenceEndpoint => ("InferenceEndpoint", "inferenceendpoints"),
        };
        core_resource(name, plural)
    }
}

/// Dynamic core operations share the same registry as typed Kubernetes resources.
pub(crate) fn core_resource(kind: &str, plural: &str) -> ApiResource {
    ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk(
            prokrust_api::resource_api_group(kind).expect("known core resource kind"),
            prokrust_api::RESOURCE_VERSION,
            kind,
        ),
        plural,
    )
}

/// Initialize TLS at the shared construction boundary: library callers and
/// workers do not necessarily execute the web binary's main function. Google
/// SDK dependencies can enable aws-lc alongside our selected ring provider.
pub(crate) fn client_from_config(config: Config) -> Result<Client, kube::Error> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Concurrent first callers may race; either installs the same provider.
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    Client::try_from(config)
}

pub(crate) fn workspace_title(namespace: &Namespace) -> Option<String> {
    let title = namespace
        .metadata
        .annotations
        .as_ref()?
        .get(crate::title::ANNOTATION)?
        .trim();
    (!title.is_empty()).then(|| title.to_owned())
}

/// Live enrollment metadata. The installation client is used only for the
/// two namespace reads here. Resource authorization stays with the caller.
#[derive(Debug)]
pub(crate) struct Workspace {
    pub name: String,
    pub uid: String,
    pub installation_uid: String,
    pub phase: EnrollmentPhase,
    pub artifact_irsa: Option<String>,
}

impl Workspace {
    pub(crate) async fn get(
        state: &Kubernetes,
        name: &str,
        admit: bool,
    ) -> Result<Self, ConnectError> {
        validate_identity(name, "workspace")?;
        let namespaces = Api::<Namespace>::all(
            client_from_config(state.broker_config.clone()).map_err(kube_error)?,
        );
        let installation = &state.broker_config.default_namespace;
        let (workspace, system) =
            tokio::try_join!(namespaces.get(name), namespaces.get(installation))
                .map_err(kube_error)?;
        let phase = namespace_enrollment(&workspace, installation)
            .filter(|phase| {
                system.metadata.name.as_deref() == Some(installation.as_str())
                    && workspace.metadata.name.as_deref() == Some(name)
                    && system.metadata.deletion_timestamp.is_none()
                    && (!admit || *phase == EnrollmentPhase::Ready)
            })
            .ok_or_else(|| {
                error(
                    ErrorCode::PermissionDenied,
                    "Workspace is not enrolled for this operation",
                )
            })?;
        let (Some(uid), Some(installation_uid)) = (
            workspace.metadata.uid,
            system.metadata.uid.filter(|v| !v.is_empty()),
        ) else {
            return Err(error(
                ErrorCode::Unavailable,
                "Workspace enrollment identity unavailable",
            ));
        };
        Ok(Self {
            name: name.into(),
            uid,
            installation_uid,
            phase,
            artifact_irsa: workspace
                .metadata
                .labels
                .and_then(|m| m.get("prokrust.ai/artifact-irsa").cloned()),
        })
    }
}

pub struct Kubernetes {
    cluster: Config,
    pub(crate) connectors: prokrust_connector_control::registry::RegistrySource,
    pub(crate) broker_config: Config,
    pub(crate) placement_catalog: crate::workspace_placement::Catalog,
    pub(crate) workload_placement_profile: crate::WorkloadPlacementProfile,
    pub(crate) artifact_slots: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Kubernetes {
    pub fn new(mut cluster: Config) -> Self {
        let broker_config = cluster.clone();
        // Config::infer can load a kubeconfig, exec credential, or service account.
        // None may become a fallback identity for an API caller.
        cluster.auth_info = AuthInfo::default();
        cluster.headers.clear();
        cluster.accept_invalid_certs = false;
        Self {
            cluster,
            connectors: prokrust_connector_control::registry::RegistrySource::from_env()
                .expect("Invalid installation connector configuration"),
            broker_config,
            placement_catalog: crate::workspace_placement::Catalog::from_env()
                .expect("Invalid pod placement configuration"),
            workload_placement_profile: crate::WorkloadPlacementProfile::default(),
            artifact_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(2)),
        }
    }

    pub fn with_workload_placement(mut self, profile: crate::WorkloadPlacementProfile) -> Self {
        self.workload_placement_profile = profile;
        self
    }

    pub fn client(&self, ctx: &RequestContext) -> Result<Client, ConnectError> {
        if let Some(caller) = ctx.extensions().get::<crate::auth::access::CallerClient>() {
            return Ok(caller.0.clone());
        }
        let bearer = ctx
            .header("authorization")
            .and_then(|value| value.to_str().ok())
            .and_then(parse_bearer)
            .ok_or_else(|| {
                error(
                    ErrorCode::Unauthenticated,
                    "Kubernetes bearer token required",
                )
            })?;
        self.client_with_bearer(bearer)
    }

    pub(crate) fn client_with_bearer(&self, bearer: &str) -> Result<Client, ConnectError> {
        let mut config = self.cluster.clone();
        let mut value = HeaderValue::from_str(&format!("Bearer {bearer}"))
            .map_err(|_| error(ErrorCode::Unauthenticated, "Invalid bearer token"))?;
        value.set_sensitive(true);
        config.headers.push((AUTHORIZATION, value));
        client_from_config(config)
            .map_err(|_| error(ErrorCode::Internal, "Kubernetes client setup failed"))
    }

    pub(crate) async fn validate_placement(
        &self,
        client: Client,
        kind: Kind,
        namespace: &str,
        spec: &Value,
    ) -> Result<Vec<Value>, ConnectError> {
        if matches!(kind, Kind::ProkrustPolicy) {
            self.placement_catalog
                .validate_policy(spec, self.workload_placement_profile)?;
        }
        let references = crate::workspace_placement::references(kind, spec)?;
        self.placement_catalog
            .check_refs(
                client,
                namespace,
                &references,
                self.workload_placement_profile,
                crate::workspace_placement::requires_cuda(kind, spec),
            )
            .await
    }

    pub async fn create(
        &self,
        client: Client,
        kind: Kind,
        req: CreateResourceRequest,
    ) -> Result<Resource, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        validate_singleton(kind, &req.name)?;
        let spec = require_spec(&req.spec)?;
        validate_execution_budget(kind, &spec)?;
        validate_observation_inputs(kind, &spec)?;
        self.validate_placement(client.clone(), kind, &req.namespace, &spec)
            .await?;
        if matches!(kind, Kind::ArtifactStore) {
            serde_json::from_value::<prokrust_api::ArtifactStoreSpec>(spec.clone()).map_err(
                |_| {
                    error(
                        ErrorCode::InvalidArgument,
                        "ArtifactStore requires exactly one inline S3 or GCS storage backend",
                    )
                },
            )?;
        }

        if matches!(kind, Kind::Table) {
            crate::connectors::validate_table_source(self, client.clone(), &req.namespace, &spec)
                .await?;
        }
        let resource = kind.resource();
        let api = api(client, &req.namespace, kind);
        let object = DynamicObject::new(&req.name, &resource)
            .within(&req.namespace)
            .data(json!({"spec": spec}));
        let created = api
            .create(&PostParams::default(), &object)
            .await
            .map_err(kube_error)?;
        project(created)
    }

    pub async fn update(
        &self,
        client: Client,
        kind: Kind,
        req: UpdateResourceRequest,
    ) -> Result<Resource, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        validate_singleton(kind, &req.name)?;
        require_nonempty(&req.uid, "uid")?;
        require_nonempty(&req.resource_version, "resource_version")?;
        let spec = require_spec(&req.spec)?;
        validate_execution_budget(kind, &spec)?;
        validate_observation_inputs(kind, &spec)?;
        self.validate_placement(client.clone(), kind, &req.namespace, &spec)
            .await?;
        if matches!(kind, Kind::Table) {
            crate::connectors::validate_table_source(self, client.clone(), &req.namespace, &spec)
                .await?;
        }
        let api = api(client, &req.namespace, kind);
        let mut object = api.get(&req.name).await.map_err(kube_error)?;
        if matches!(kind, Kind::ProkrustPolicy | Kind::BallistaCluster)
            && crate::setup::managed(&object.metadata)
        {
            return Err(error(
                ErrorCode::FailedPrecondition,
                "Resource is managed by Helm or GitOps; export the reviewed change to its owning configuration",
            ));
        }
        check_uid(&object, &req.uid)?;
        if object.metadata.resource_version.as_deref() != Some(&req.resource_version) {
            return Err(error(ErrorCode::Aborted, "Resource version changed"));
        }
        object.metadata.resource_version = Some(req.resource_version);
        object.data["spec"] = spec;
        let updated = api
            .replace(&req.name, &PostParams::default(), &object)
            .await
            .map_err(kube_error)?;
        project(updated)
    }

    pub async fn get(
        &self,
        client: Client,
        kind: Kind,
        req: GetResourceRequest,
    ) -> Result<Resource, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        validate_singleton(kind, &req.name)?;
        let mut item = api(client, &req.namespace, kind)
            .get(&req.name)
            .await
            .map_err(kube_error)?;
        if matches!(kind, Kind::ProkrustPolicy)
            && let Some(placement) = self.placement_catalog.options(
                &item.data["spec"]["execution"],
                self.workload_placement_profile,
            )?
        {
            if item.data["status"].is_null() {
                item.data["status"] = json!({});
            }
            item.data["status"]["placement"] = placement;
        }
        project(item)
    }

    pub async fn list(
        &self,
        client: Client,
        kind: Kind,
        req: ListResourcesRequest,
    ) -> Result<ListResourcesResponse, ConnectError> {
        validate_namespace(&req.namespace)?;
        if req.page_size < 0 || req.page_size > 500 {
            return Err(error(
                ErrorCode::InvalidArgument,
                "page_size must be 0..500",
            ));
        }
        let limit = if req.page_size == 0 {
            100
        } else {
            req.page_size as u32
        };
        if matches!(kind, Kind::PredictionQuery) {
            return crate::query_list::list(
                client,
                &req.namespace,
                limit as usize,
                &req.page_token,
            )
            .await;
        }
        let mut params = ListParams::default().limit(limit);
        if !req.page_token.is_empty() {
            params = params.continue_token(&req.page_token);
        }
        let list = api(client, &req.namespace, kind)
            .list(&params)
            .await
            .map_err(kube_error)?;
        Ok(ListResourcesResponse {
            resources: list
                .items
                .into_iter()
                .map(project)
                .collect::<Result<_, _>>()?,
            next_page_token: list.metadata.continue_.unwrap_or_default(),
            resource_version: list.metadata.resource_version.unwrap_or_default(),
            ..Default::default()
        })
    }

    pub async fn cancel(
        &self,
        client: Client,
        kind: Kind,
        req: CancelResourceRequest,
    ) -> Result<Resource, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        require_nonempty(&req.uid, "uid")?;
        let api = api(client.clone(), &req.namespace, kind);
        let current = api.get(&req.name).await.map_err(kube_error)?;
        check_uid(&current, &req.uid)?;
        if req.resource_version.is_empty()
            || current.metadata.resource_version.as_deref() != Some(&req.resource_version)
        {
            return Err(error(
                ErrorCode::Aborted,
                "Resource changed; refresh before cancellation",
            ));
        }
        if current.metadata.deletion_timestamp.is_some() {
            return Err(error(
                ErrorCode::FailedPrecondition,
                "Deletion is already pending; controller cleanup must finish before the resource disappears",
            ));
        }
        if matches!(kind, Kind::TableSnapshot | Kind::GraphSnapshot) {
            let r = current
                .data
                .pointer("/status/activeBuildRef")
                .ok_or_else(|| {
                    error(
                        ErrorCode::FailedPrecondition,
                        "Snapshot has no active build to cancel",
                    )
                })?;
            let build = crate::kubernetes::api(client.clone(), &req.namespace, Kind::SnapshotBuild)
                .get(r["name"].as_str().unwrap_or_default())
                .await
                .map_err(kube_error)?;
            let result = crate::snapshot_build::cancel(
                client,
                CancelResourceRequest {
                    namespace: req.namespace.clone(),
                    name: r["name"].as_str().unwrap_or_default().into(),
                    uid: r["uid"].as_str().unwrap_or_default().into(),
                    resource_version: build.metadata.resource_version.unwrap_or_default(),
                    ..Default::default()
                },
            )
            .await?;
            if result.disposition
                == crate::proto::prokrust::api::v1alpha1::CancellationDisposition::TooLate
            {
                return Err(error(
                    ErrorCode::FailedPrecondition,
                    "Build is committing; cancellation is too late",
                ));
            }
            return project(current);
        }
        let patch = json!({"metadata": {
            "resourceVersion": current.metadata.resource_version,
            "annotations": {(CANCEL_ANNOTATION): "true"}
        }});
        let updated = api
            .patch(
                &req.name,
                &PatchParams {
                    field_manager: Some("prokrust-web-controls".into()),
                    ..Default::default()
                },
                &Patch::Merge(&patch),
            )
            .await
            .map_err(kube_error)?;
        project(updated)
    }

    pub async fn watch(
        &self,
        client: Client,
        kind: Kind,
        req: WatchResourceRequest,
    ) -> Result<ServiceStream<WatchResourceResponse>, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        let api = api(client, &req.namespace, kind);
        let current = api.get(&req.name).await.map_err(kube_error)?;
        if !req.uid.is_empty() {
            check_uid(&current, &req.uid)?;
        }
        let uid = current.metadata.uid.clone().unwrap_or_default();
        let name = req.name;
        let mut version = current
            .metadata
            .resource_version
            .clone()
            .unwrap_or_default();
        let stream = async_stream::try_stream! {
            yield watch_event(WatchEventType::Snapshot, current)?;
            let deadline = tokio::time::Instant::now() + STREAM_LIFETIME;
            let params = WatchParams::default().fields(&format!("metadata.name={name}")).timeout(60);
            loop {
                if tokio::time::Instant::now() >= deadline { break; }
                let mut events = api.watch(&params, &version).await.map_err(kube_error)?.boxed();
                while let Some(event) = tokio::time::timeout_at(deadline, events.next()).await
                    .map_err(|_| error(ErrorCode::DeadlineExceeded, "Watch lifetime reached"))? {
                    match event.map_err(kube_error)? {
                        WatchEvent::Added(object) | WatchEvent::Modified(object) => {
                            if object.metadata.uid.as_deref() != Some(&uid) {
                                Err(error(ErrorCode::FailedPrecondition, "Resource UID changed"))?;
                            }
                            version = object.metadata.resource_version.clone().unwrap_or(version);
                            yield watch_event(WatchEventType::Modified, object)?;
                        }
                        WatchEvent::Deleted(object) => {
                            if object.metadata.uid.as_deref() == Some(&uid) {
                                yield watch_event(WatchEventType::Deleted, object)?;
                                return;
                            }
                        }
                        WatchEvent::Bookmark(bookmark) => version = bookmark.metadata.resource_version,
                        WatchEvent::Error(status) if status.code == 410 => {
                            let refreshed = api.get(&name).await.map_err(kube_error)?;
                            if refreshed.metadata.uid.as_deref() != Some(&uid) {
                                Err(error(ErrorCode::FailedPrecondition, "Resource UID changed"))?;
                            }
                            version = refreshed.metadata.resource_version.clone().unwrap_or(version);
                            yield watch_event(WatchEventType::Modified, refreshed)?;
                            break;
                        }
                        WatchEvent::Error(status) => Err(error(ErrorCode::Unavailable, status.message))?,
                    }
                }
            }
        };
        Ok(Box::pin(stream))
    }

    pub async fn log_targets(
        &self,
        client: Client,
        kind: Kind,
        req: ListLogTargetsRequest,
    ) -> Result<ListLogTargetsResponse, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        require_nonempty(&req.uid, "uid")?;
        let (workflow_name, workflow_uid) =
            workflow_for_owner(client.clone(), kind, &req.namespace, &req.name, &req.uid).await?;
        let pods: Api<Pod> = Api::namespaced(client, &req.namespace);
        let selector = format!("workflows.argoproj.io/workflow={workflow_name}");
        let list = pods
            .list(&ListParams::default().labels(&selector))
            .await
            .map_err(kube_error)?;
        let mut targets = Vec::new();
        for pod in list
            .items
            .into_iter()
            .filter(|pod| pod_owned_by(pod, &workflow_uid))
        {
            let pod_name = pod.metadata.name.unwrap_or_default();
            let phase = pod
                .status
                .and_then(|status| status.phase)
                .unwrap_or_default();
            if let Some(spec) = pod.spec {
                for container in spec
                    .init_containers
                    .unwrap_or_default()
                    .into_iter()
                    .chain(spec.containers)
                {
                    targets.push(LogTarget {
                        pod_name: pod_name.clone(),
                        container: container.name,
                        phase: phase.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        targets.sort_by(|a, b| (&a.pod_name, &a.container).cmp(&(&b.pod_name, &b.container)));
        Ok(ListLogTargetsResponse {
            targets,
            ..Default::default()
        })
    }

    pub async fn logs(
        &self,
        client: Client,
        kind: Kind,
        req: StreamLogsRequest,
    ) -> Result<ServiceStream<StreamLogsResponse>, ConnectError> {
        validate_identity(&req.namespace, &req.name)?;
        require_nonempty(&req.uid, "uid")?;
        validate_name(&req.pod_name)?;
        require_nonempty(&req.container, "container")?;
        if req.tail_lines < 0 || req.tail_lines > 10_000 {
            return Err(error(
                ErrorCode::InvalidArgument,
                "tail_lines must be 0..10000",
            ));
        }
        let (_, workflow_uid) =
            workflow_for_owner(client.clone(), kind, &req.namespace, &req.name, &req.uid).await?;
        let pods: Api<Pod> = Api::namespaced(client, &req.namespace);
        let pod = pods.get(&req.pod_name).await.map_err(kube_error)?;
        if !pod_owned_by(&pod, &workflow_uid) {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Pod is not owned by this job's Workflow",
            ));
        }
        if !pod.spec.as_ref().is_some_and(|spec| {
            spec.containers
                .iter()
                .chain(spec.init_containers.iter().flatten())
                .any(|container| container.name == req.container)
        }) {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Container is not in the Pod",
            ));
        }
        let params = LogParams {
            container: Some(req.container.clone()),
            follow: req.follow,
            tail_lines: (req.tail_lines > 0).then_some(req.tail_lines),
            ..Default::default()
        };
        let reader = pods
            .log_stream(&req.pod_name, &params)
            .await
            .map_err(kube_error)?;
        let pod_name = req.pod_name;
        let container = req.container;
        let stream = async_stream::try_stream! {
            let mut lines = reader.lines();
            let deadline = tokio::time::Instant::now() + STREAM_LIFETIME;
            loop {
                let next = match tokio::time::timeout_at(deadline, lines.next()).await {
                    Ok(next) => next,
                    Err(_) => break,
                };
                match next {
                    Some(Ok(line)) => yield StreamLogsResponse {
                        pod_name: pod_name.clone(),
                        container: container.clone(),
                        line,
                        ..Default::default()
                    },
                    Some(Err(_)) => Err(error(ErrorCode::Unavailable, "Pod log stream failed"))?,
                    None => break,
                }
            }
        };
        Ok(Box::pin(stream))
    }
}

fn validate_singleton(kind: Kind, name: &str) -> Result<(), ConnectError> {
    if matches!(
        kind,
        Kind::ArtifactStore | Kind::ProkrustPolicy | Kind::BallistaCluster
    ) && name != "default"
    {
        return Err(error(
            ErrorCode::InvalidArgument,
            "Setup resources must be named default",
        ));
    }
    Ok(())
}

pub(crate) fn api(client: Client, namespace: &str, kind: Kind) -> Api<DynamicObject> {
    Api::namespaced_with(client, namespace, &kind.resource())
}

pub(crate) fn project(object: DynamicObject) -> Result<Resource, ConnectError> {
    let value = serde_json::to_value(&object).map_err(internal_error)?;
    let metadata = value.get("metadata").cloned().unwrap_or_default();
    serde_json::from_value(json!({
        "namespace": object.metadata.namespace.unwrap_or_default(),
        "name": object.metadata.name.unwrap_or_default(),
        "uid": object.metadata.uid.unwrap_or_default(),
        "resourceVersion": object.metadata.resource_version.unwrap_or_default(),
        "generation": object.metadata.generation.unwrap_or_default().to_string(),
        "spec": value.get("spec"),
        "status": value.get("status"),
        "labels": object.metadata.labels.unwrap_or_default(),
        "annotations": object.metadata.annotations.unwrap_or_default(),
        "creationTimestamp": metadata.get("creationTimestamp"),
        "deletionTimestamp": metadata.get("deletionTimestamp"),
    }))
    .map_err(internal_error)
}

// Preflight only the new input fields. Preserve the submitted spec verbatim so
// Kubernetes admission remains authoritative for immutable and deferred inputs.
fn validate_observation_inputs(kind: Kind, spec: &Value) -> Result<(), ConnectError> {
    let invalid =
        |field: &str, reason: &str| error(ErrorCode::InvalidArgument, format!("{field}: {reason}"));
    let (template, prefix) = match kind {
        Kind::TrainingRun => (spec, "spec"),
        Kind::TrainingStudy => (&spec["template"], "spec.template"),
        Kind::PredictionRun => {
            if let Some(raw) = spec.get("expertOverrides") {
                let field = "spec.expertOverrides";
                if spec["anchorTime"].is_null() {
                    return Err(invalid(field, "expert overrides require an anchorTime"));
                }
                serde_json::from_value::<prokrust_api::ExpertOverrides>(raw.clone())
                    .map_err(|_| invalid(field, "supply numeric strengths between zero and one"))?
                    .validate()
                    .map_err(|reason| invalid(field, reason))?;
            }
            return Ok(());
        }
        Kind::InferenceEndpoint => {
            if !spec["requestContext"].is_null() {
                let context: prokrust_api::RequestContext =
                    serde_json::from_value(spec["requestContext"].clone()).map_err(|_| {
                        invalid("spec.requestContext", "invalid table list or limits")
                    })?;
                context
                    .validate()
                    .map_err(|message| invalid("spec.requestContext", message))?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    if !template["anchors"].is_null() {
        let field = format!("{prefix}.anchors");
        let anchors: prokrust_api::TrainingAnchors =
            serde_json::from_value(template["anchors"].clone()).map_err(|_| {
                invalid(
                    &field,
                    "provide start, end and exactly one of step or event",
                )
            })?;
        anchors
            .validate()
            .map_err(|message| invalid(&field, message))?;
        if template["split"]["type"] != "TemporalRatio" {
            return Err(invalid(&field, "anchors require a TemporalRatio split"));
        }
    }
    let visibility_field = format!("{prefix}.model.relationVisibility");
    let visibility: Option<prokrust_api::RelationVisibility> =
        serde_json::from_value(template["model"]["relationVisibility"].clone()).map_err(|_| {
            invalid(
                &visibility_field,
                "choose Masked or HistoricalOnly for targetRelation",
            )
        })?;
    if matches!(kind, Kind::TrainingStudy) {
        let objective: Option<prokrust_api::StudyObjective> =
            serde_json::from_value(spec["objective"].clone())
                .map_err(|_| invalid("spec.objective", "unknown study objective"))?;
        if spec.get("constraints").is_some()
            || objective.is_some_and(|o| o.temporal_metric().is_some())
        {
            let study: prokrust_api::TrainingStudySpec = serde_json::from_value(spec.clone())
                .map_err(|_| invalid("spec", "invalid training study or constraint fields"))?;
            study
                .validate_selection()
                .map_err(|reason| invalid("spec", reason))?;
        }
    }
    let factorized = template["model"]["family"] == "IndependentTemporalV2";
    let cuda = crate::workspace_placement::requires_cuda(kind, spec);
    if factorized {
        let model: prokrust_api::TrainingModel = serde_json::from_value(template["model"].clone())
            .map_err(|_| {
                invalid(
                    &format!("{prefix}.model"),
                    "invalid factorized model settings",
                )
            })?;
        let resources = serde_json::from_value(template["resources"].clone())
            .map_err(|_| invalid(&format!("{prefix}.resources"), "invalid training budget"))?;
        model
            .validate_family(&resources, !template["anchors"].is_null())
            .map_err(|reason| invalid(&format!("{prefix}.model.family"), reason))?;
        if cuda && !template["cpuWorkers"].is_null() && template["cpuWorkers"] != 1 {
            return Err(invalid(
                &format!("{prefix}.cpuWorkers"),
                "IndependentTemporalV2 CUDA training requires one CPU worker",
            ));
        }
    }
    if matches!(kind, Kind::TrainingStudy)
        && (!spec["grid"]["expertPlans"].is_null() || (factorized && !spec["grid"].is_null()))
    {
        let grid: prokrust_api::TrainingStudyGrid = serde_json::from_value(spec["grid"].clone())
            .map_err(|_| invalid("spec.grid", "invalid study grid"))?;
        if factorized {
            if grid
                .validation_metrics
                .iter()
                .any(|m| *m != prokrust_api::ValidationMetric::NdcgAtK)
            {
                return Err(invalid(
                    "spec.grid.validationMetrics",
                    "IndependentTemporalV2 requires NdcgAtK",
                ));
            }
            if cuda && grid.expert_plans.iter().any(|p| !p.eligibility().1) {
                return Err(invalid(
                    "spec.grid.expertPlans",
                    "IndependentTemporalV2 CUDA requires positive discovery in every trial",
                ));
            }
            if grid.expert_plans.iter().any(|p| !p.is_mixture()) {
                return Err(invalid(
                    "spec.grid.expertPlans",
                    "IndependentTemporalV2 requires explicit strengths",
                ));
            }
        }
        let policy: Option<prokrust_api::LinkTraining> =
            serde_json::from_value(template["model"]["linkTraining"].clone()).map_err(|_| {
                invalid(
                    "spec.template.model.linkTraining",
                    "invalid link training settings",
                )
            })?;
        grid.validate_expert_plans_for_visibility(policy.as_ref(), visibility.as_ref())
            .map_err(|reason| invalid("spec.grid.expertPlans", reason))?;
    }
    if !template["model"]["linkTraining"].is_null() {
        let field = format!("{prefix}.model.linkTraining");
        if template["anchors"].is_null() {
            return Err(invalid(&field, "linkTraining requires temporal anchors"));
        }
        let options: prokrust_api::LinkTraining =
            serde_json::from_value(template["model"]["linkTraining"].clone())
                .map_err(|_| invalid(&field, "invalid link training settings"))?;
        options
            .validate_for_visibility(visibility.as_ref())
            .map_err(|reason| invalid(&field, reason))?;
        if options.loss == Some(prokrust_api::LinkTrainingLoss::BprWithBce) {
            let grid = spec["grid"]["validationMetrics"].as_array();
            // A study always trains its template as well as the grid variants.
            for value in std::iter::once(&template["model"]["validationMetric"])
                .chain(grid.into_iter().flatten())
            {
                let metric: Option<prokrust_api::ValidationMetric> =
                    serde_json::from_value(value.clone())
                        .map_err(|_| invalid(&field, "invalid validationMetric"))?;
                options
                    .validate_checkpoint(metric.as_ref())
                    .map_err(|reason| invalid(&field, reason))?;
            }
        }
    }
    if visibility.is_some_and(|v| {
        v.target_relation == prokrust_api::TargetRelationVisibility::HistoricalOnly
    }) && template["anchors"].is_null()
    {
        return Err(invalid(
            &visibility_field,
            "HistoricalOnly requires temporal anchors",
        ));
    }
    Ok(())
}

fn validate_execution_budget(kind: Kind, spec: &Value) -> Result<(), ConnectError> {
    const GPU: &str = "nvidia.com/gpu";
    fn check_gpu(resources: &Value, field: &str) -> Result<(), ConnectError> {
        match (resources["requests"].get(GPU), resources["limits"].get(GPU)) {
            (None, None) => Ok(()),
            (Some(request), Some(limit)) if request == "1" && limit == "1" => Ok(()),
            _ => Err(error(
                ErrorCode::InvalidArgument,
                format!("{field} requires nvidia.com/gpu set to 1 in both requests and limits"),
            )),
        }
    }
    let (path, field) = match kind {
        Kind::InferenceEndpoint => return check_gpu(&spec["resources"], "spec.resources"),
        Kind::TrainingRun | Kind::PredictionRun => ("/resources", "spec.resources"),
        Kind::TrainingStudy => ("/template/resources", "spec.template.resources"),
        _ => return Ok(()),
    };
    fn validate(value: &Value, field: &str) -> Result<(), ConnectError> {
        let resources: prokrust_api::ResourceRequirements = serde_json::from_value(value.clone())
            .map_err(|_| {
            error(
                ErrorCode::InvalidArgument,
                format!("{field}: invalid resource budget"),
            )
        })?;
        prokrust_api::validate_licensed_cpu(&resources)
            .map(|_| ())
            .map_err(|cause| {
                error(
                    ErrorCode::InvalidArgument,
                    format!("{}: {field}.{}: {cause}", cause.code(), cause.field()),
                )
            })
    }
    validate(spec.pointer(path).unwrap_or(&Value::Null), field)?;
    if matches!(kind, Kind::PredictionRun) {
        if ["requests", "limits"]
            .iter()
            .any(|section| spec["resources"][*section].get(GPU).is_some())
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Request the NVIDIA GPU only in spec.predictorResources",
            ));
        }
        if let Some(resources) = spec
            .get("predictorResources")
            .filter(|value| !value.is_null())
        {
            validate(resources, "spec.predictorResources")?;
            check_gpu(resources, "spec.predictorResources")?;
        }
    }
    Ok(())
}

fn watch_event(
    kind: WatchEventType,
    object: DynamicObject,
) -> Result<WatchResourceResponse, ConnectError> {
    Ok(WatchResourceResponse {
        r#type: kind.into(),
        resource: project(object)?.into(),
        ..Default::default()
    })
}

fn require_spec<T: serde::Serialize>(field: &T) -> Result<Value, ConnectError> {
    let mut value = serde_json::to_value(field).map_err(internal_error)?;
    if !value.is_object() {
        return Err(error(
            ErrorCode::InvalidArgument,
            "spec must be a JSON object",
        ));
    }
    normalize_struct_numbers(&mut value)?;
    Ok(value)
}

pub(crate) fn normalize_struct_numbers(value: &mut Value) -> Result<(), ConnectError> {
    match value {
        Value::Array(items) => {
            for item in items {
                normalize_struct_numbers(item)?;
            }
        }
        Value::Object(fields) => {
            for item in fields.values_mut() {
                normalize_struct_numbers(item)?;
            }
        }
        Value::Number(number) => {
            let Some(float) = number.as_f64() else {
                return Ok(());
            };
            // google.protobuf.Struct stores every number as f64. Preserve
            // Kubernetes integer validation without pretending large integers
            // survived a lossy protobuf conversion.
            if !float.is_finite() || float.abs() > 9_007_199_254_740_991.0 {
                return Err(error(
                    ErrorCode::InvalidArgument,
                    "spec number exceeds protobuf Struct precision",
                ));
            }
            if float.fract() == 0.0 {
                *value = Value::from(float as i64);
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_identity(namespace: &str, name: &str) -> Result<(), ConnectError> {
    validate_namespace(namespace)?;
    validate_name(name)
}

fn validate_namespace(namespace: &str) -> Result<(), ConnectError> {
    if namespace.len() > 63 {
        return Err(error(ErrorCode::InvalidArgument, "Invalid namespace"));
    }
    validate_name(namespace)
}

fn validate_name(name: &str) -> Result<(), ConnectError> {
    if name.is_empty()
        || name.len() > 253
        || !name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.')
    {
        return Err(error(ErrorCode::InvalidArgument, "Invalid Kubernetes name"));
    }
    Ok(())
}

pub(crate) fn require_nonempty(value: &str, field: &str) -> Result<(), ConnectError> {
    if value.is_empty() {
        Err(error(
            ErrorCode::InvalidArgument,
            format!("{field} required"),
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn check_uid(object: &DynamicObject, uid: &str) -> Result<(), ConnectError> {
    if object.metadata.uid.as_deref() == Some(uid) {
        Ok(())
    } else {
        Err(error(ErrorCode::FailedPrecondition, "Resource UID changed"))
    }
}

fn pod_owned_by(pod: &Pod, workflow_uid: &str) -> bool {
    pod.metadata
        .owner_references
        .as_ref()
        .is_some_and(|owners| {
            owners.iter().any(|owner| {
                owner.kind == "Workflow"
                    && owner.uid == workflow_uid
                    && owner.controller == Some(true)
            })
        })
}

pub(crate) async fn workflow_for_owner(
    client: Client,
    kind: Kind,
    namespace: &str,
    name: &str,
    uid: &str,
) -> Result<(String, String), ConnectError> {
    let owner = api(client.clone(), namespace, kind)
        .get(name)
        .await
        .map_err(kube_error)?;
    check_uid(&owner, uid)?;
    let owner = if matches!(kind, Kind::TableSnapshot | Kind::GraphSnapshot) {
        let reference = owner
            .data
            .pointer("/status/activeBuildRef")
            .or_else(|| owner.data.pointer("/status/lastBuildRef"))
            .ok_or_else(|| {
                error(
                    ErrorCode::NotFound,
                    "Build history is unavailable; published artifacts remain readable",
                )
            })?;
        let build = api(client.clone(), namespace, Kind::SnapshotBuild)
            .get(reference["name"].as_str().unwrap_or_default())
            .await
            .map_err(kube_error)?;
        check_uid(&build, reference["uid"].as_str().unwrap_or_default())?;
        crate::snapshot_build::authorize_target(client.clone(), namespace, &build).await?;
        build
    } else {
        if matches!(kind, Kind::SnapshotBuild) {
            crate::snapshot_build::authorize_target(client.clone(), namespace, &owner).await?;
        }
        owner
    };
    let uid = owner
        .metadata
        .uid
        .as_deref()
        .ok_or_else(|| error(ErrorCode::DataLoss, "Execution owner UID missing"))?;
    let reference = owner
        .data
        .pointer("/status/workflowRef")
        .ok_or_else(|| error(ErrorCode::FailedPrecondition, "Job has no Workflow yet"))?;
    let workflow_name = reference
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| error(ErrorCode::FailedPrecondition, "Workflow name missing"))?;
    let workflow_uid = reference
        .get("uid")
        .and_then(Value::as_str)
        .ok_or_else(|| error(ErrorCode::FailedPrecondition, "Workflow UID missing"))?;
    validate_name(workflow_name)?;
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("argoproj.io", "v1alpha1", "Workflow"),
        "workflows",
    );
    let workflows: Api<DynamicObject> = Api::namespaced_with(client, namespace, &resource);
    let workflow = workflows.get(workflow_name).await.map_err(kube_error)?;
    if workflow.metadata.uid.as_deref() != Some(workflow_uid)
        || workflow
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get(OWNER_UID_ANNOTATION))
            .map(String::as_str)
            != Some(uid)
        || !workflow
            .metadata
            .owner_references
            .as_ref()
            .is_some_and(|refs| {
                refs.iter().any(|r| {
                    r.uid == uid
                        && r.controller == Some(true)
                        && r.kind
                            == owner
                                .types
                                .as_ref()
                                .map(|t| t.kind.as_str())
                                .unwrap_or_default()
                })
            })
    {
        return Err(error(
            ErrorCode::FailedPrecondition,
            "Workflow ownership changed",
        ));
    }
    Ok((workflow_name.to_owned(), workflow_uid.to_owned()))
}

fn parse_bearer(value: &str) -> Option<&str> {
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("Bearer")
        && !token.is_empty()
        && !token.contains(char::is_whitespace))
    .then_some(token)
}

pub(crate) fn kube_error(err: kube::Error) -> ConnectError {
    match err {
        kube::Error::Api(status) => {
            let code = match status.code {
                400 | 422 => ErrorCode::InvalidArgument,
                401 => ErrorCode::Unauthenticated,
                403 => ErrorCode::PermissionDenied,
                404 => ErrorCode::NotFound,
                409 => ErrorCode::Aborted,
                410 => ErrorCode::OutOfRange,
                429 => ErrorCode::ResourceExhausted,
                503 | 504 => ErrorCode::Unavailable,
                _ => ErrorCode::Internal,
            };
            error(code, status.message)
        }
        _ => error(ErrorCode::Unavailable, "Kubernetes request failed"),
    }
}

fn internal_error(err: impl std::fmt::Display) -> ConnectError {
    error(
        ErrorCode::Internal,
        format!("Resource conversion failed: {err}"),
    )
}

fn error(code: ErrorCode, message: impl Into<String>) -> ConnectError {
    ConnectError::new(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Body,
        http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
        response::IntoResponse,
        routing::get,
    };

    #[tokio::test]
    async fn library_client_construction_initializes_tls_without_binary_main() {
        let client = client_from_config(Config::new(
            "https://kubernetes.default.svc".parse().unwrap(),
        ));
        assert!(client.is_ok());
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        // Repeated construction is safe once the process provider is selected.
        assert!(
            client_from_config(Config::new(
                "https://kubernetes.default.svc".parse().unwrap(),
            ))
            .is_ok()
        );
    }

    #[test]
    fn bearer_token_is_required_and_not_reinterpreted() {
        assert_eq!(parse_bearer("Bearer abc.def"), Some("abc.def"));
        assert_eq!(parse_bearer("bearer abc"), Some("abc"));
        assert_eq!(parse_bearer("Basic abc"), None);
        assert_eq!(parse_bearer("Bearer abc def"), None);
        assert_eq!(parse_bearer("Bearer "), None);
    }

    #[test]
    fn names_cannot_escape_field_selector() {
        assert!(validate_name("train-run-1").is_ok());
        assert!(validate_name("run,metadata.name=other").is_err());
        assert!(validate_name("-run").is_err());
    }

    #[test]
    fn inferred_credentials_are_removed() {
        let mut config = Config::new("https://kubernetes.default.svc".parse().unwrap());
        config.auth_info.token_file =
            Some("/var/run/secrets/kubernetes.io/serviceaccount/token".into());
        config
            .headers
            .push((AUTHORIZATION, HeaderValue::from_static("Bearer inherited")));
        let api = Kubernetes::new(config);
        assert!(api.cluster.auth_info.token.is_none());
        assert!(api.cluster.auth_info.token_file.is_none());
        assert!(api.cluster.headers.is_empty());
    }

    #[test]
    fn observation_preflight_rejects_invalid_limits_and_ambiguous_anchors() {
        let mut template = json!({"anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z",
            "event":{"table":"orders","entityRelation":"orders-user_id-users"}},
            "model":{"relationVisibility":{"targetRelation":"HistoricalOnly"}},"split":{"type":"TemporalRatio"}});
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_ok());
        assert!(
            validate_observation_inputs(Kind::TrainingStudy, &json!({"template":template})).is_ok()
        );
        template["anchors"]["step"] = json!("1d");
        let rejected =
            validate_observation_inputs(Kind::TrainingStudy, &json!({"template":template}))
                .unwrap_err();
        assert!(rejected.message.unwrap().contains("spec.template.anchors"));
        template.as_object_mut().unwrap().remove("anchors");
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_err());
        let mut endpoint = json!({"requestContext":{"tables":[{"alias":"items","maxRows":3}],"maxBytes":300,"excludeContextCandidates":true}});
        assert!(validate_observation_inputs(Kind::InferenceEndpoint, &endpoint).is_ok());
        endpoint["requestContext"]["maxStalenessSeconds"] = json!(2592001);
        assert!(validate_observation_inputs(Kind::InferenceEndpoint, &endpoint).is_err());
        endpoint["requestContext"] = json!({"env":"forged"});
        assert!(validate_observation_inputs(Kind::InferenceEndpoint, &endpoint).is_err());
        assert!(validate_observation_inputs(Kind::InferenceEndpoint, &json!({})).is_ok());
    }

    #[test]
    fn factorized_preflight_accepts_one_gpu_and_rejects_incompatible_trials() {
        let mut template = json!({
            "anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"30d"},
            "split":{"type":"TemporalRatio"}, "resources":{"requests":{"cpu":"2"}},
            "model":{
                "family":"IndependentTemporalV2", "hiddenDimension":8, "layers":1,
                "fanout":[2], "temporalStrategy":"Last", "dropout":0.0, "learningRate":0.01,
                "batchSize":2, "maxEpochs":1, "earlyStoppingPatience":1, "validationMetric":"NdcgAtK",
                "relationVisibility":{"targetRelation":"HistoricalOnly"},
                "linkTraining":{"experts":{"repeat":1,"discovery":0.5}}
            }
        });
        let validate_study = |template: &Value, grid: Value| {
            validate_observation_inputs(
                Kind::TrainingStudy,
                &json!({"template":template,"grid":grid}),
            )
        };
        validate_observation_inputs(Kind::TrainingRun, &template).unwrap();
        validate_study(&template, json!({"expertPlans":[{"repeat":0.25}]})).unwrap();
        assert!(validate_study(&template, json!({"expertPlans":[{}]})).is_err());
        assert!(validate_study(&template, json!({"validationMetrics":["RecallAtK"]})).is_err());
        template["resources"]["requests"]["nvidia.com/gpu"] = json!("1");
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_err());
        template["resources"]["limits"] = json!({"nvidia.com/gpu":"1"});
        validate_observation_inputs(Kind::TrainingRun, &template).unwrap();
        validate_study(&template, json!({"expertPlans":[{"discovery":0.9}]})).unwrap();
        assert!(
            validate_study(
                &template,
                json!({"expertPlans":[{"discovery":0,"repeat":1}]})
            )
            .is_err()
        );
        template["cpuWorkers"] = json!(2);
        assert!(validate_study(&template, json!({})).is_err());
        template["cpuWorkers"] = json!(1);
        template["model"]["linkTraining"]["experts"]["discovery"] = json!(0);
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_err());
    }

    #[test]
    fn link_training_preflight_validates_both_paths_without_rewriting_the_spec() {
        let mut template = json!({"anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"30d"},
            "model":{"linkTraining":{"negativeSampling":"MixedHard","hardPoolSize":8}},"split":{"type":"TemporalRatio"}});
        let check = |template: &Value, valid: bool| {
            for (kind, wire, field) in [
                (
                    Kind::TrainingRun,
                    template.clone(),
                    "spec.model.linkTraining",
                ),
                (
                    Kind::TrainingStudy,
                    json!({"template":template}),
                    "spec.template.model.linkTraining",
                ),
            ] {
                let result = validate_observation_inputs(kind, &wire);
                if valid {
                    result.unwrap();
                } else {
                    assert!(result.unwrap_err().message.unwrap().contains(field));
                }
            }
        };
        check(&template, true);
        template["model"]["linkTraining"]["hardPoolSize"] = json!(1);
        check(&template, false);
        template["model"]["linkTraining"] = json!({"negativeSampling":"Uniform","hardPoolSize":4});
        check(&template, false);
        template["model"]["linkTraining"] = json!({"negativeSampling":"Uniform"});
        check(&template, true);
        template["model"]["linkTraining"] =
            json!({"negativeSampling":"Stratified","pairFeatures":"HistoryV1"});
        check(&template, false);
        template["model"]["relationVisibility"] = json!({"targetRelation":"Masked"});
        check(&template, false);
        template["model"]["relationVisibility"] = json!({"targetRelation":"HistoricalOnly"});
        check(&template, true);
        template["model"]["linkTraining"]["negativeSampling"] = json!("Uniform");
        check(&template, false);
        template["model"]["linkTraining"]["negativeSampling"] = json!("UniformEligible");
        check(&template, true);
        template["model"]["linkTraining"] = json!({"excludeSeen":true});
        check(&template, true);
        template["model"]["relationVisibility"] = json!({"targetRelation":"Masked"});
        check(&template, false);
        template["model"]["relationVisibility"] = json!({"targetRelation":"HistoricalOnly"});
        template["model"]["linkTraining"] =
            json!({"negativeSampling":"UniformEligible","excludeSeen":true});
        check(&template, true);
        template["model"]["linkTraining"]["negativeSampling"] = json!("Stratified");
        check(&template, false);
        template["model"]["linkTraining"]["negativeSampling"] = json!("UniformEligible");
        template["model"]["linkTraining"]["excludeSeen"] = json!("true");
        check(&template, false);
        template["model"]["linkTraining"]["excludeSeen"] = json!(true);
        template.as_object_mut().unwrap().remove("anchors");
        check(&template, false);
    }

    #[test]
    fn study_preflight_validates_selection_without_changing_checkpoints() {
        let mut study = json!({
            "template":{
                "anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"4h"},
                "queryRef":{"name":"query"},
                "graphSnapshotSource":{"kind":"SnapshotPreparation","name":"prep"},
                "split":{"type":"TemporalRatio","train":0.7,"validation":0.15,"test":0.15},
                "model":{"hiddenDimension":8,"layers":1,"fanout":[4],"temporalStrategy":"Last",
                    "dropout":0.0,"learningRate":0.001,"batchSize":2,"maxEpochs":3,
                    "earlyStoppingPatience":1,"validationMetric":"NdcgAtK",
                    "relationVisibility":{"targetRelation":"HistoricalOnly"}},
                "resources":{"requests":{"cpu":"1"}}
            },
            "objective":"ValidationDiscoveryRecallAtK","seeds":["42"],
            "grid":{},"maxTrials":1,"maxConcurrentTrials":1,
            "constraints":[
                {"metric":"ValidationNdcgAtK","baseline":"PersonalFrequency","minRatio":0.95},
                {"metric":"ValidationRepeatShareAtK","min":0.3,"max":0.7}
            ]
        });
        let original = study.clone();
        validate_observation_inputs(Kind::TrainingStudy, &study).unwrap();
        assert_eq!(study, original);
        for bad in [
            json!({"metric":"ValidationNdcgAtK","minRatio":1.0}),
            json!({"metric":"ValidationNdcgAtK","baseline":"PersonalFrequency","minRatio":1,"max":1}),
            json!({"metric":"ValidationRepeatShareAtK","min":0.9,"max":0.1}),
            json!({"metric":"ValidationRepeatShareAtK","min":-1}),
            json!({"metric":"ValidationRecallAtK","max":1}),
        ] {
            study["constraints"][0] = bad;
            assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        }
        study["constraints"] = json!([]);
        study["template"]["model"]["relationVisibility"]["targetRelation"] = json!("Masked");
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        study["objective"] = json!("ValidationNdcgAtK");
        validate_observation_inputs(Kind::TrainingStudy, &study).unwrap();
    }

    #[test]
    fn temporal_mixtures_support_simple_studies_and_partial_batch_overrides() {
        let mut study = json!({"template":{"anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"4h"},"split":{"type":"TemporalRatio"},
            "model":{"relationVisibility":{"targetRelation":"HistoricalOnly"}}},
            "grid":{"expertPlans":[{"discovery":0.5},{"seasonality":0}]}});
        validate_observation_inputs(Kind::TrainingStudy, &study).unwrap();
        study["template"]["model"]["relationVisibility"] = Value::Null;
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        study["template"]["model"]["relationVisibility"] =
            json!({"targetRelation":"HistoricalOnly"});
        study["grid"]["expertPlans"][0] = json!({"repeat":0});
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        let mut run = json!({"expertOverrides":{"repeat":0.25}});
        assert!(validate_observation_inputs(Kind::PredictionRun, &run).is_err());
        run["anchorTime"] = json!("2025-01-01T00:00:00Z");
        validate_observation_inputs(Kind::PredictionRun, &run).unwrap();
        for bad in [
            Value::Null,
            json!({}),
            json!({"repeat":null}),
            json!({"discovery":2}),
            json!({"repeat":0,"discovery":0}),
        ] {
            run["expertOverrides"] = bad;
            assert!(validate_observation_inputs(Kind::PredictionRun, &run).is_err());
        }
    }

    #[test]
    fn expert_preflight_accepts_profile_overrides_only_with_pair_history() {
        let mut study = json!({"template":{
            "anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"4h"},
            "split":{"type":"TemporalRatio"},
            "model":{"relationVisibility":{"targetRelation":"HistoricalOnly"},
                "linkTraining":{"pairFeatures":"HistoryV1","negativeSampling":"Stratified"}}
        },"grid":{"expertPlans":[{},{"discoveryWeight":1300}]}});
        let original = study.clone();
        validate_observation_inputs(Kind::TrainingStudy, &study).unwrap();
        assert_eq!(study, original);
        for bad in [
            json!({"recencyScale":0}),
            json!({"repeatWeight":0,"discoveryWeight":0}),
            json!({"peerWeight":4001}),
            json!({"unknown":4}),
        ] {
            study["grid"]["expertPlans"][0] = bad;
            assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        }
        study["grid"]["expertPlans"][0] = json!({});
        study["template"]["model"]["linkTraining"]["pairFeatures"] = Value::Null;
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        let mut run = original["template"].clone();
        run["model"]["linkTraining"]["experts"] = json!({"recencyScale":4500});
        assert!(validate_observation_inputs(Kind::TrainingRun, &run).is_err());
    }

    #[test]
    fn pairwise_loss_checks_the_template_as_well_as_its_grid() {
        let mut template = json!({"anchors":{"start":"2025-01-01T00:00:00Z","end":"2026-01-01T00:00:00Z","step":"30d"},
            "model":{"linkTraining":{"loss":"BprWithBce"}},"split":{"type":"TemporalRatio"}});
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_err());
        let mut study =
            json!({"template":template,"grid":{"validationMetrics":["NdcgAtK","RecallAtK"]}});
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        study["template"]["model"]["validationMetric"] = json!("NdcgAtK");
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_ok());
        study["grid"]["validationMetrics"][0] = json!("TaskLoss");
        assert!(validate_observation_inputs(Kind::TrainingStudy, &study).is_err());
        template["model"]["validationMetric"] = json!("RecallAtK");
        assert!(validate_observation_inputs(Kind::TrainingRun, &template).is_ok());
        assert!(
            validate_observation_inputs(
                Kind::TrainingStudy,
                &json!({"template":template,"grid":{"validationMetrics":[]}})
            )
            .is_ok()
        );
    }

    #[test]
    fn licensed_budget_errors_target_exact_run_or_study_field() {
        for kind in [Kind::TrainingRun, Kind::PredictionRun, Kind::TrainingStudy] {
            let spec = |resources: Value| {
                if matches!(kind, Kind::TrainingStudy) {
                    json!({"template":{"resources":resources}})
                } else {
                    json!({"resources":resources})
                }
            };
            let expected = if matches!(kind, Kind::TrainingStudy) {
                "spec.template.resources"
            } else {
                "spec.resources"
            };
            let missing = validate_execution_budget(kind, &spec(json!({"requests":{"cpu":"1"}})))
                .unwrap_err();
            assert_eq!(missing.code, ErrorCode::InvalidArgument);
            assert!(
                missing
                    .message
                    .unwrap()
                    .contains(&format!("LicensedCpuLimitRequired: {expected}.limits.cpu"))
            );
            let excessive = validate_execution_budget(
                kind,
                &spec(json!({"requests":{"cpu":"1001m"},"limits":{"cpu":"1"}})),
            )
            .unwrap_err();
            assert!(
                excessive
                    .message
                    .unwrap()
                    .contains(&format!("CpuRequestExceedsLimit: {expected}.requests.cpu"))
            );
            assert!(
                validate_execution_budget(kind, &spec(json!({"requests":{},"limits":{"cpu":"1"}})))
                    .is_ok()
            );
        }
        assert!(validate_execution_budget(Kind::TableSnapshot, &json!({})).is_ok());
    }

    #[test]
    fn endpoint_gpu_is_single_and_matched() {
        let check = |resources: Value| {
            validate_execution_budget(Kind::InferenceEndpoint, &json!({"resources":resources}))
        };
        check(json!({"requests":{"cpu":"1"}})).unwrap();
        check(json!({"requests":{"nvidia.com/gpu":"1"},"limits":{"nvidia.com/gpu":"1"}})).unwrap();
        assert!(check(json!({"requests":{"nvidia.com/gpu":"1"}})).is_err());
        assert!(check(json!({"limits":{"nvidia.com/gpu":"1"}})).is_err());
        assert!(
            check(json!({"requests":{"nvidia.com/gpu":"2"},"limits":{"nvidia.com/gpu":"2"}}))
                .is_err()
        );
    }

    #[test]
    fn prediction_gpu_is_reserved_only_for_scoring() {
        let budget = json!({"requests":{"cpu":"1","nvidia.com/gpu":"1"},"limits":{"cpu":"1","nvidia.com/gpu":"1"}});
        let mut spec = json!({"resources":{"requests":{"cpu":"1"},"limits":{"cpu":"1"}},"predictorResources":budget});
        assert!(validate_execution_budget(Kind::PredictionRun, &spec).is_ok());
        for section in ["requests", "limits"] {
            let mut missing = spec.clone();
            missing["predictorResources"][section]
                .as_object_mut()
                .unwrap()
                .remove("nvidia.com/gpu");
            assert!(validate_execution_budget(Kind::PredictionRun, &missing).is_err());
            let mut misplaced = spec.clone();
            misplaced["resources"][section]["nvidia.com/gpu"] = json!("1");
            assert!(validate_execution_budget(Kind::PredictionRun, &misplaced).is_err());
        }
        spec["predictorResources"]["limits"]["nvidia.com/gpu"] = json!("2");
        assert!(validate_execution_budget(Kind::PredictionRun, &spec).is_err());
    }

    #[test]
    fn prediction_override_requires_its_own_licensed_cpu_budget() {
        let mut spec = json!({"resources":{"requests":{},"limits":{"cpu":"1"}}});
        assert!(validate_execution_budget(Kind::PredictionRun, &spec).is_ok());
        for (resources, diagnostic) in [
            (
                json!({"requests":{"cpu":"1"}}),
                "LicensedCpuLimitRequired: spec.predictorResources.limits.cpu",
            ),
            (
                json!({"requests":{"cpu":"1001m"},"limits":{"cpu":"1"}}),
                "CpuRequestExceedsLimit: spec.predictorResources.requests.cpu",
            ),
        ] {
            spec["predictorResources"] = resources;
            let error = validate_execution_budget(Kind::PredictionRun, &spec).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument);
            assert!(error.message.unwrap().contains(diagnostic));
        }
        spec["predictorResources"] = json!({"requests":{"cpu":"0"},"limits":{"cpu":"500m"}});
        assert!(validate_execution_budget(Kind::PredictionRun, &spec).is_ok());
        spec["resources"] = json!({"requests":{"cpu":"1"}});
        let error = validate_execution_budget(Kind::PredictionRun, &spec).unwrap_err();
        assert!(error.message.unwrap().contains("spec.resources.limits.cpu"));
    }

    #[test]
    fn dynamic_resources_match_beta_registry_and_typed_resources() {
        for (kind, group, plural) in [
            (Kind::Table, "data.prokrust.ai", "tables"),
            (Kind::TableSnapshot, "data.prokrust.ai", "tablesnapshots"),
            (Kind::Graph, "data.prokrust.ai", "graphs"),
            (Kind::GraphSnapshot, "data.prokrust.ai", "graphsnapshots"),
            (
                Kind::SnapshotPreparation,
                "data.prokrust.ai",
                "snapshotpreparations",
            ),
            (Kind::SnapshotBuild, "data.prokrust.ai", "snapshotbuilds"),
            (Kind::TrainingRun, "ml.prokrust.ai", "trainingruns"),
            (Kind::TrainingStudy, "ml.prokrust.ai", "trainingstudies"),
            (Kind::PredictionQuery, "ml.prokrust.ai", "predictionqueries"),
            (Kind::Model, "ml.prokrust.ai", "models"),
            (Kind::PredictionRun, "ml.prokrust.ai", "predictionruns"),
            (
                Kind::InferenceEndpoint,
                "ml.prokrust.ai",
                "inferenceendpoints",
            ),
            (
                Kind::ArtifactStore,
                "platform.prokrust.ai",
                "artifactstores",
            ),
            (
                Kind::ProkrustPolicy,
                "platform.prokrust.ai",
                "prokrustpolicies",
            ),
            (
                Kind::BallistaCluster,
                "platform.prokrust.ai",
                "ballistaclusters",
            ),
        ] {
            let resource = kind.resource();
            assert_eq!(resource.group, group);
            assert_eq!(resource.version, "v1beta1");
            assert_eq!(resource.plural, plural);
        }
        assert_eq!(
            Kind::Table.resource().api_version,
            <prokrust_api::Table as kube::Resource>::api_version(&())
        );
        assert_eq!(
            Kind::TrainingRun.resource().api_version,
            <prokrust_api::TrainingRun as kube::Resource>::api_version(&())
        );
        assert_eq!(
            Kind::ArtifactStore.resource().api_version,
            <prokrust_api::ArtifactStore as kube::Resource>::api_version(&())
        );
        for retired in [
            "S3Connection",
            "GCSConnection",
            "BigQueryConnection",
            "CatalogConnection",
        ] {
            assert!(prokrust_api::resource_api_group(retired).is_none());
        }
    }

    #[test]
    fn resource_projection_keeps_spec_status_and_identity() {
        let ar = Kind::TrainingRun.resource();
        let mut object = DynamicObject::new("run-1", &ar).within("team-a")
            .data(json!({"spec": {"graphSnapshotRef": {"name": "graph-1"}}, "status": {"phase": "Pending", "conditions": [{"type":"Ready","status":"False","reason":"LicenseCapacityUnavailable","message":"Waiting for licensed capacity","observedGeneration":3}]}}));
        object.metadata.uid = Some("uid-1".into());
        object.metadata.resource_version = Some("42".into());
        object.metadata.generation = Some(3);
        object.metadata.deletion_timestamp =
            Some(serde_json::from_value(json!("2026-10-30T12:00:00Z")).unwrap());
        let resource = project(object).unwrap();
        assert_eq!(resource.namespace, "team-a");
        assert_eq!(resource.uid, "uid-1");
        assert_eq!(resource.resource_version, "42");
        assert_eq!(resource.generation, 3);
        assert!(
            resource
                .deletion_timestamp
                .starts_with("2026-10-30T12:00:00")
        );
        assert_eq!(
            serde_json::to_value(&resource.spec).unwrap()["graphSnapshotRef"]["name"],
            "graph-1"
        );
        assert_eq!(
            serde_json::to_value(&resource.status).unwrap()["phase"],
            "Pending"
        );
        assert_eq!(
            serde_json::to_value(&resource.status).unwrap()["conditions"][0]["reason"],
            "LicenseCapacityUnavailable"
        );
    }

    #[test]
    fn spec_requires_json_object() {
        let valid: CreateResourceRequest = serde_json::from_value(json!({
            "namespace": "team-a", "name": "run-1", "spec": {"trainingConfig": {"epochs": 1}}
        }))
        .unwrap();
        assert_eq!(
            require_spec(&valid.spec).unwrap()["trainingConfig"]["epochs"],
            1
        );
        assert!(require_spec(&CreateResourceRequest::default().spec).is_err());
        let mut too_large = json!({"value": 9_007_199_254_740_992.0});
        assert!(normalize_struct_numbers(&mut too_large).is_err());
    }

    #[tokio::test]
    async fn kubernetes_requests_use_only_the_caller_token() {
        async fn resource(headers: HeaderMap) -> impl IntoResponse {
            if headers
                .get(AUTHORIZATION)
                .and_then(|header| header.to_str().ok())
                != Some("Bearer caller")
            {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "kind": "Status", "apiVersion": "v1", "status": "Failure",
                        "reason": "Forbidden", "message": "forbidden", "code": 403
                    })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "23"},
                "spec": {"epochs": 3}, "status": {"phase": "Running"}
            }))).into_response()
        }
        let app = Router::new().route(
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run-1",
            get(resource),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut config = Config::new(format!("http://{addr}").parse().unwrap());
        config
            .headers
            .push((AUTHORIZATION, HeaderValue::from_static("Bearer privileged")));
        let api = Kubernetes::new(config);
        let request = GetResourceRequest {
            namespace: "team-a".into(),
            name: "run-1".into(),
            ..Default::default()
        };

        let missing = api
            .client(&RequestContext::new(HeaderMap::new()))
            .err()
            .unwrap();
        assert_eq!(missing.code, ErrorCode::Unauthenticated);

        let mut denied_headers = HeaderMap::new();
        denied_headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer denied"));
        let denied = api
            .get(
                api.client(&RequestContext::new(denied_headers)).unwrap(),
                Kind::TrainingRun,
                request.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::PermissionDenied);

        let mut allowed_headers = HeaderMap::new();
        allowed_headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer caller"));
        let allowed = api
            .get(
                api.client(&RequestContext::new(allowed_headers)).unwrap(),
                Kind::TrainingRun,
                request,
            )
            .await
            .unwrap();
        assert_eq!(allowed.uid, "owner-1");
        assert_eq!(
            serde_json::to_value(&allowed.status).unwrap()["phase"],
            "Running"
        );
        server.abort();
    }

    #[tokio::test]
    async fn watch_sends_snapshot_then_kubernetes_change() {
        async fn current() -> Json<Value> {
            Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "23"},
                "spec": {"epochs": 3}, "status": {"phase": "Pending"}
            }))
        }
        async fn changes() -> impl IntoResponse {
            let event = json!({
                "type": "MODIFIED", "object": {
                    "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                    "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "24"},
                    "spec": {"epochs": 3}, "status": {"phase": "Running"}
                }
            });
            (
                [(CONTENT_TYPE, "application/json")],
                Body::from(format!("{event}\n")),
            )
        }
        let app = Router::new()
            .route(
                "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run-1",
                get(current),
            )
            .route(
                "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns",
                get(changes),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = Kubernetes::new(Config::new(format!("http://{addr}").parse().unwrap()));
        let req = WatchResourceRequest {
            namespace: "team-a".into(),
            name: "run-1".into(),
            uid: "owner-1".into(),
            ..Default::default()
        };
        let mut stream = api
            .watch(
                client_from_config(api.cluster.clone()).unwrap(),
                Kind::TrainingRun,
                req,
            )
            .await
            .unwrap();
        let snapshot = stream.next().await.unwrap().unwrap();
        assert_eq!(snapshot.r#type, WatchEventType::Snapshot);
        assert_eq!(
            serde_json::to_value(&snapshot.resource).unwrap()["status"]["phase"],
            "Pending"
        );
        let changed = stream.next().await.unwrap().unwrap();
        assert_eq!(changed.r#type, WatchEventType::Modified);
        assert_eq!(
            serde_json::to_value(&changed.resource).unwrap()["status"]["phase"],
            "Running"
        );
        server.abort();
    }

    #[tokio::test]
    async fn logs_require_workflow_and_pod_ownership() {
        async fn owner() -> Json<Value> {
            Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "23"},
                "spec": {"epochs": 3},
                "status": {"workflowRef": {"name": "wf-1", "uid": "workflow-1"}}
            }))
        }
        async fn workflow() -> Json<Value> {
            Json(json!({
                "apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
                "metadata": {"name": "wf-1", "namespace": "team-a", "uid": "workflow-1",
                    "annotations": {OWNER_UID_ANNOTATION: "owner-1"},
                    "ownerReferences":[{"apiVersion":"ml.prokrust.ai/v1beta1","kind":"TrainingRun","name":"run-1","uid":"owner-1","controller":true}]},
                "spec": {}
            }))
        }
        async fn good_pod() -> Json<Value> {
            Json(json!({
                "apiVersion": "v1", "kind": "Pod",
                "metadata": {"name": "pod-1", "namespace": "team-a",
                    "ownerReferences": [{"apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
                        "name": "wf-1", "uid": "workflow-1", "controller": true}]},
                "spec": {"containers": [{"name": "main", "image": "busybox"}]}
            }))
        }
        async fn wrong_pod() -> Json<Value> {
            Json(json!({
                "apiVersion": "v1", "kind": "Pod",
                "metadata": {"name": "pod-2", "namespace": "team-a",
                    "ownerReferences": [{"apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
                        "name": "other", "uid": "workflow-2", "controller": true}]},
                "spec": {"containers": [{"name": "main", "image": "busybox"}]}
            }))
        }
        async fn pods() -> Json<Value> {
            Json(json!({
                "apiVersion": "v1", "kind": "PodList", "metadata": {"resourceVersion": "23"},
                "items": [
                    {
                        "apiVersion": "v1", "kind": "Pod",
                        "metadata": {"name": "pod-1", "namespace": "team-a",
                            "ownerReferences": [{"apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
                                "name": "wf-1", "uid": "workflow-1", "controller": true}]},
                        "spec": {"containers": [{"name": "main", "image": "busybox"}]}
                    },
                    {
                        "apiVersion": "v1", "kind": "Pod",
                        "metadata": {"name": "pod-2", "namespace": "team-a",
                            "ownerReferences": [{"apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
                                "name": "other", "uid": "workflow-2", "controller": true}]},
                        "spec": {"containers": [{"name": "main", "image": "busybox"}]}
                    }
                ]
            }))
        }
        let app = Router::new()
            .route(
                "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run-1",
                get(owner),
            )
            .route(
                "/apis/argoproj.io/v1alpha1/namespaces/team-a/workflows/wf-1",
                get(workflow),
            )
            .route("/api/v1/namespaces/team-a/pods/pod-1", get(good_pod))
            .route("/api/v1/namespaces/team-a/pods/pod-2", get(wrong_pod))
            .route("/api/v1/namespaces/team-a/pods", get(pods))
            .route(
                "/api/v1/namespaces/team-a/pods/pod-1/log",
                get(|| async { "first\nsecond\n" }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = Kubernetes::new(Config::new(format!("http://{addr}").parse().unwrap()));
        let client = client_from_config(api.cluster.clone()).unwrap();
        let targets = api
            .log_targets(
                client.clone(),
                Kind::TrainingRun,
                ListLogTargetsRequest {
                    namespace: "team-a".into(),
                    name: "run-1".into(),
                    uid: "owner-1".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(targets.targets.len(), 1);
        assert_eq!(targets.targets[0].pod_name, "pod-1");
        let mut request = StreamLogsRequest {
            namespace: "team-a".into(),
            name: "run-1".into(),
            uid: "owner-1".into(),
            pod_name: "pod-2".into(),
            container: "main".into(),
            ..Default::default()
        };
        let denied = api
            .logs(client.clone(), Kind::TrainingRun, request.clone())
            .await
            .err()
            .unwrap();
        assert_eq!(denied.code, ErrorCode::PermissionDenied);
        request.pod_name = "pod-1".into();
        let mut stream = api.logs(client, Kind::TrainingRun, request).await.unwrap();
        assert_eq!(stream.next().await.unwrap().unwrap().line, "first");
        assert_eq!(stream.next().await.unwrap().unwrap().line, "second");
        assert!(stream.next().await.is_none());
        server.abort();
    }

    #[tokio::test]
    async fn cancellation_uses_uid_and_resource_version() {
        async fn current() -> Json<Value> {
            Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "23"},
                "spec": {"epochs": 3}
            }))
        }
        async fn patched(body: String) -> impl IntoResponse {
            let patch: Value = serde_json::from_str(&body).unwrap();
            if patch["metadata"]["resourceVersion"] != "23"
                || patch["metadata"]["annotations"][CANCEL_ANNOTATION] != "true"
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1",
                    "resourceVersion": "24", "annotations": {(CANCEL_ANNOTATION): "true"}},
                "spec": {"epochs": 3}
            }))
            .into_response()
        }
        let app = Router::new().route(
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run-1",
            get(current).patch(patched),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = Kubernetes::new(Config::new(format!("http://{addr}").parse().unwrap()));
        let client = client_from_config(api.cluster.clone()).unwrap();
        let mut req = CancelResourceRequest {
            namespace: "team-a".into(),
            name: "run-1".into(),
            uid: "other".into(),
            ..Default::default()
        };
        let denied = api
            .cancel(client.clone(), Kind::TrainingRun, req.clone())
            .await
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::FailedPrecondition);
        req.uid = "owner-1".into();
        req.resource_version = "22".into();
        assert_eq!(
            api.cancel(client.clone(), Kind::TrainingRun, req.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::Aborted
        );
        req.resource_version = "23".into();
        let cancelled = api.cancel(client, Kind::TrainingRun, req).await.unwrap();
        assert_eq!(
            cancelled
                .annotations
                .get(CANCEL_ANNOTATION)
                .map(String::as_str),
            Some("true")
        );
        server.abort();
    }
}
