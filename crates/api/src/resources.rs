use std::collections::BTreeMap;

use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::common::{
    ArtifactReference, Capabilities, ChildReference, Condition, ConnectionReference,
    DefinitionPhase, Diagnostic, Failure, LocalObjectReference, PinnedResourceReference,
    PolicyReference, PreviousReady, ResourceRequirements, WorkflowOwnerStatus,
};
use crate::policy::DeploymentMode;

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum S3AuthType {
    Secret,
    WorkloadIdentity,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum S3WorkloadIdentityProvider {
    #[serde(rename = "IRSA")]
    Irsa,
    #[serde(rename = "EKSPodIdentity")]
    EksPodIdentity,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct S3WorkloadIdentity {
    /// Select IRSA or EKSPodIdentity to match how the cluster binds this Kubernetes service
    /// account to AWS IAM.
    pub provider: S3WorkloadIdentityProvider,
    /// Use the ARN of the AWS role approved for this workload identity and storage access.
    #[schemars(pattern(r"^arn:(aws|aws-us-gov|aws-cn):iam::[0-9]{12}:role/([A-Za-z0-9+=,.@_-]+/)*[A-Za-z0-9+=,.@_-]{1,64}$"), length(max = 2048))]
    pub role_arn: String,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(self.accessKeyIdKey == 'AWS_ACCESS_KEY_ID' && self.secretAccessKeyKey == 'AWS_SECRET_ACCESS_KEY' && (!has(self.sessionTokenKey) || self.sessionTokenKey == 'AWS_SESSION_TOKEN')) || (self.accessKeyIdKey == 'accessKeyId' && self.secretAccessKeyKey == 'secretAccessKey' && (!has(self.sessionTokenKey) || self.sessionTokenKey == 'sessionToken'))"
)]
pub struct SecretAuthReference {
    /// Use the workspace Secret containing the access credentials selected for this connection.
    pub name: String,
    /// Selects the Secret entry that holds the AWS access key ID. Use AWS_ACCESS_KEY_ID or
    /// accessKeyId to match the Secret.
    pub access_key_id_key: String,
    /// Selects the entry holding the matching secret access key. Use AWS_SECRET_ACCESS_KEY with
    /// AWS_ACCESS_KEY_ID, or secretAccessKey with accessKeyId.
    pub secret_access_key_key: String,
    /// For temporary credentials, select AWS_SESSION_TOKEN or sessionToken in the same naming
    /// scheme. Omit it for credentials without a session token.
    pub session_token_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(self.type == 'Secret' && has(self.secretRef) && !has(self.workloadIdentity)) || (self.type == 'WorkloadIdentity' && has(self.workloadIdentity) && !has(self.secretRef))"
)]
pub struct S3Auth {
    /// Select Secret for credentials held in Kubernetes. Select WorkloadIdentity for an IAM
    /// role supplied to the workload.
    #[serde(rename = "type")]
    pub type_: S3AuthType,
    /// Locates S3 credentials for Secret authentication. Use only with type Secret. Keep the
    /// credential values in the referenced Secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<SecretAuthReference>,
    /// Defines the AWS role binding used in WorkloadIdentity mode. Select this branch when the
    /// workload obtains credentials through its Kubernetes identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_identity: Option<S3WorkloadIdentity>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TlsSettings {
    /// Enables server certificate verification. HTTPS requires verification in the current
    /// connection profile. An explicitly admitted HTTP SeaweedFS endpoint uses false.
    pub verify: bool,
    /// Schema reference for a custom certificate authority. The current connection profile
    /// rejects custom CA bundles. Omit this field.
    pub ca_bundle_secret_ref: Option<LocalObjectReference>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.prefix != '' && !self.prefix.startsWith('/') && !self.prefix.contains('//') && !self.prefix.split('/').exists(x, x == '.' || x == '..')"
)]
#[x_kube(
    validation = "self.auth.type != 'WorkloadIdentity' || (has(self.serviceAccountName) && self.serviceAccountName.matches('^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$') && self.tls.verify && !has(self.tls.caBundleSecretRef))"
)]
#[x_kube(
    validation = "self.auth.type != 'WorkloadIdentity' || !has(self.endpoint) || self.endpoint == 'https://s3.' + self.region + '.amazonaws.com' || self.endpoint == 'https://s3.dualstack.' + self.region + '.amazonaws.com' || self.endpoint == 'https://s3.' + self.region + '.amazonaws.com.cn' || self.endpoint == 'https://s3.dualstack.' + self.region + '.amazonaws.com.cn'"
)]
#[x_kube(
    validation = "self.auth.type != 'WorkloadIdentity' || !has(self.endpoint) || (self.auth.workloadIdentity.roleArn.startsWith('arn:aws-cn:') ? (self.region.startsWith('cn-') && self.endpoint.endsWith('.amazonaws.com.cn')) : (self.endpoint.endsWith('.amazonaws.com') && (self.auth.workloadIdentity.roleArn.startsWith('arn:aws-us-gov:') ? self.region.startsWith('us-gov-') : (!self.region.startsWith('cn-') && !self.region.startsWith('us-gov-')))))"
)]
pub struct S3ConnectionSpec {
    /// Kubernetes service account for the S3 access probe. Supply the account bound to the
    /// approved IAM role when using workload identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_name: Option<String>,
    /// Name of the existing bucket where Prokrust writes artifacts. Choose the bucket covered
    /// by the workspace storage policy and permissions.
    pub bucket: String,
    /// Restricts artifact keys to a directory-like prefix inside the bucket. Use a different
    /// prefix to separate workspace data in a shared bucket.
    pub prefix: String,
    /// Region used for S3 requests and request signing. Match the bucket's AWS region or the
    /// configured region of the compatible endpoint.
    pub region: String,
    /// Overrides the S3 service address. Use a policy-approved URL for an S3-compatible store.
    /// AWS workload identity permits only the supported regional AWS endpoints.
    pub endpoint: Option<String>,
    /// Puts the bucket name in the URL path. Enable this for a compatible service that requires
    /// path-style addressing. Match the storage policy.
    pub force_path_style: bool,
    /// Configures TLS for the S3 endpoint. Choose settings that match its scheme and the
    /// installation's connection policy.
    pub tls: TlsSettings,
    /// Selects how the storage workflow authenticates to S3. Choose a Secret or a workload
    /// identity that the storage policy permits.
    pub auth: S3Auth,
    /// Sets Kubernetes resource requests and limits for the S3 access probe. These values apply
    /// when spec.probeResources is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_resources: Option<ResourceRequirements>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct S3ConnectionStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<DefinitionPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_ref: Option<ChildReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_probe_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconcile_time: Option<String>,
}

/// ADC configuration contains no credentials. External-account configuration is
/// mounted from a namespace-local ConfigMap; projected tokens rotate in the pod.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GcpAuth {
    /// Supplies the external-account configuration and audience for a projected Kubernetes
    /// token. Omit it when native Google workload credentials are available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub federation: Option<GcpFederation>,
}
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.audience != '' && self.configKey != ''")]
pub struct GcpFederation {
    /// Identifies the local ConfigMap containing the external-account configuration. Use the
    /// configuration prepared for this Google identity.
    pub config_map_ref: LocalObjectReference,
    /// Key in the ConfigMap that contains the external-account configuration file. Match the
    /// data key used by your administrator.
    pub config_key: String,
    /// Audience for the projected identity token. Use the value trusted by the workload
    /// identity provider for this federation configuration.
    pub audience: String,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.bucket != '' && self.prefix != '' && !self.prefix.startsWith('/') && !self.prefix.contains('//') && !self.prefix.split('/').exists(x, x == '.' || x == '..')"
)]
pub struct GCSConnectionSpec {
    /// Name of the existing Google Cloud Storage bucket for workspace artifacts. Choose a
    /// bucket covered by the storage policy and IAM grants.
    pub bucket: String,
    /// Restricts artifact object names to a prefix inside the GCS bucket. Choose a separate
    /// prefix for each workspace that shares the bucket.
    pub prefix: String,
    /// Kubernetes service account for the GCS probe. Select an account that can access the
    /// configured bucket and prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_name: Option<String>,
    /// Configures Google Application Default Credentials for the storage workflow. Supply
    /// federation settings when the workload uses external-account federation.
    #[serde(default)]
    pub auth: GcpAuth,
    /// Sets Kubernetes resource requests and limits for the GCS access probe. These values
    /// apply when spec.probeResources is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_resources: Option<ResourceRequirements>,
}
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.project != '' && self.jobProject != '' && self.location != '' && self.datasets.size() > 0"
)]
pub struct BigQueryConnectionSpec {
    pub project: String,
    pub job_project: String,
    pub location: String,
    pub datasets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_name: Option<String>,
    #[serde(default)]
    pub auth: GcpAuth,
    /// Required for load-job exports when working storage is not GCS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging_connection_ref: Option<ConnectionReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_resources: Option<ResourceRequirements>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PublicationMode {
    ManifestLast,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum RetentionPolicy {
    Retain,
}

/// Platform-owned artifact storage. Source provider resources are independent.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "backend", deny_unknown_fields)]
pub enum ArtifactStorage {
    S3 {
        s3: S3ConnectionSpec,
    },
    #[serde(rename = "GCS")]
    Gcs {
        gcs: GCSConnectionSpec,
    },
}

#[derive(JsonSchema)]
#[allow(dead_code)]
enum ArtifactStorageBackendSchema {
    S3,
    #[schemars(rename = "GCS")]
    Gcs,
}

// Kubernetes structural schemas declare shared fields outside unions. CEL
// enforces exclusivity while the Rust wire enum rejects mixed payloads.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct ArtifactStorageSchema {
    /// Select S3 for an S3 bucket or S3-compatible service. Select GCS for Google Cloud
    /// Storage. Supply only the matching backend block.
    backend: ArtifactStorageBackendSchema,
    /// Supplies the endpoint, object location, and credentials for an S3-backed workspace. Use
    /// the GCS block for a GCS bucket.
    s3: Option<S3ConnectionSpec>,
    /// Supplies the bucket, prefix, and authentication for a Google Cloud Storage backend.
    /// Select this block when artifacts must reside in GCS.
    gcs: Option<GCSConnectionSpec>,
}

/// Ballista reads connector control records and writes sealed table bytes.
/// Workflow credentials may additionally create control records; never project
/// those credentials into distributed executors.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "backend", deny_unknown_fields)]
pub enum ArtifactBallistaAuth {
    S3 {
        s3: S3Auth,
    },
    #[serde(rename = "GCS")]
    Gcs {
        gcs: GcpAuth,
    },
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct ArtifactBallistaAuthSchema {
    /// Specifies which credential block Ballista uses. Match storage.backend and supply only
    /// its corresponding block.
    backend: ArtifactStorageBackendSchema,
    /// Selects how the Ballista authenticates to S3. Choose a Secret or a workload identity
    /// that the storage policy permits.
    s3: Option<S3Auth>,
    /// Configures Google Application Default Credentials for the Ballista. Supply federation
    /// settings when the workload uses external-account federation.
    gcs: Option<GcpAuth>,
}

/// Configure the workspace artifact storage and publication settings. Choose credentials for
/// the storage backend and compute workers.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "ArtifactStore",
    doc = "Configures where Prokrust publishes artifacts and how it retains them.",
    plural = "artifactstores",
    namespaced,
    status = "ArtifactStoreStatus",
    validation = "self.spec == oldSelf.spec",
    validation = "self.metadata.name == 'default'",
    printcolumn(
        name = "Accepted",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Accepted')].status"
    ),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "!has(self.ballistaAuth) || self.ballistaAuth.backend == self.storage.backend"
)]
pub struct ArtifactStoreSpec {
    /// Selects an approved artifactStoreProbe template for Pods that check the store. Use
    /// it when access to storage requires a specific node pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects the object store for workflow artifacts. Choose the destination when you
    /// provision the workspace's immutable default ArtifactStore.
    #[schemars(with = "ArtifactStorageSchema")]
    #[x_kube(
        validation = "(self.backend == 'S3' && has(self.s3) && !has(self.gcs)) || (self.backend == 'GCS' && has(self.gcs) && !has(self.s3))"
    )]
    pub storage: ArtifactStorage,
    /// Supplies separate storage credentials for Ballista. Use this when executors need
    /// artifact access but the workflow identity has broader write permissions. It keeps the
    /// same bucket and prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<ArtifactBallistaAuthSchema>")]
    #[x_kube(
        validation = "(self.backend == 'S3' && has(self.s3) && !has(self.gcs)) || (self.backend == 'GCS' && has(self.gcs) && !has(self.s3))"
    )]
    pub ballista_auth: Option<ArtifactBallistaAuth>,
    /// ManifestLast is the only supported mode. Readers can use the manifest as the publication
    /// point after artifact data has been written.
    pub publication: PublicationMode,
    /// Retain is the only policy in this release. It keeps stored artifacts. This release
    /// defines no expiry interval in the store.
    pub retention_policy: RetentionPolicy,
    /// Sets Kubernetes resource requests and limits for the artifact access probe. This setting
    /// takes precedence over the selected backend’s probe settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_resources: Option<ResourceRequirements>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ArtifactStoreStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<DefinitionPhase>,
    /// Digest of the interpreted definition. Check readiness and generation before using it to
    /// pin a dependent resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// Reference to the storage probe. Inspect it to diagnose an unsuccessful capability check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_ref: Option<ChildReference>,
    /// Time of the last recorded probe. Use it to judge how recent the reported capabilities or
    /// readiness are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_probe_time: Option<String>,
    /// Time after which the storage probe result is stale. Check the next probe before relying
    /// on reported capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_expires_at: Option<String>,
    /// Operations verified by the artifact store probe. Use these results to diagnose a missing
    /// storage capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    /// Time of the most recent reconciliation, when reported. Use the observed generation to
    /// check whether it covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconcile_time: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaExecutorSpec {
    /// Number of execution slots advertised by one executor. Select a value that its CPU
    /// allocation can sustain.
    pub vcores: i32,
    /// Memory budget for an executor's query memory pool. Size it below the container memory
    /// limit to leave room for process overhead.
    pub memory_pool: String,
    /// Sets Kubernetes resource requests and limits for each Ballista executor. Allow room for
    /// the configured memory pool and execution slots.
    pub resources: ResourceRequirements,
}

/// Configure the scheduler and executor capacity that distributed jobs can use.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "BallistaCluster",
    doc = "Configures a Ballista scheduler and its executors for distributed workloads.",
    plural = "ballistaclusters",
    namespaced,
    status = "BallistaClusterStatus",
    validation = "self.spec.release == oldSelf.spec.release && self.spec.schedulerImage == oldSelf.spec.schedulerImage && self.spec.executorImage == oldSelf.spec.executorImage && self.spec.artifactStoreRef == oldSelf.spec.artifactStoreRef && self.spec.executorReplicas == oldSelf.spec.executorReplicas && self.spec.targetPartitions == oldSelf.spec.targetPartitions && self.spec.maxConcurrentProducers == oldSelf.spec.maxConcurrentProducers && self.spec.executor == oldSelf.spec.executor && has(self.spec.schedulerResources) == has(oldSelf.spec.schedulerResources) && (!has(self.spec.schedulerResources) || self.spec.schedulerResources == oldSelf.spec.schedulerResources) && has(self.spec.probeResources) == has(oldSelf.spec.probeResources) && (!has(self.spec.probeResources) || self.spec.probeResources == oldSelf.spec.probeResources) && has(self.spec.schedulerPlacementTemplateRef) == has(oldSelf.spec.schedulerPlacementTemplateRef) && (!has(self.spec.schedulerPlacementTemplateRef) || self.spec.schedulerPlacementTemplateRef == oldSelf.spec.schedulerPlacementTemplateRef) && has(self.spec.executorPlacementTemplateRef) == has(oldSelf.spec.executorPlacementTemplateRef) && (!has(self.spec.executorPlacementTemplateRef) || self.spec.executorPlacementTemplateRef == oldSelf.spec.executorPlacementTemplateRef) && has(self.spec.probePlacementTemplateRef) == has(oldSelf.spec.probePlacementTemplateRef) && (!has(self.spec.probePlacementTemplateRef) || self.spec.probePlacementTemplateRef == oldSelf.spec.probePlacementTemplateRef)",
    validation = "self.metadata.name == 'default'",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.release == '54.1.0' && self.maxConcurrentProducers >= 1 && self.maxConcurrentProducers <= 16 && self.executorReplicas >= 1 && self.executorReplicas <= 1024 && self.targetPartitions >= 1 && (!has(self.capacity) || (self.capacity.idleTimeoutSeconds >= 30 && self.capacity.idleTimeoutSeconds <= 86400))"
)]
pub struct BallistaClusterSpec {
    /// Selects an approved ballistaScheduler template. Use it to keep the scheduler on
    /// nodes with stable availability while executors use a separate pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduler_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an approved ballistaExecutor template. Use it to place distributed data
    /// workers on nodes with the memory or network access the workload needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an approved ballistaProbe template for cluster checks. Use it when those
    /// Pods need different scheduling rules from the executors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Controls when scheduler and executor pods run. Omit this block to keep fixed capacity,
    /// or use it for on-demand operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<BallistaCapacitySpec>,
    /// Pins the Ballista runtime contract. This CRD requires 54.1.0. Select compatible
    /// scheduler and executor images for that release.
    pub release: String,
    /// Container image used by the scheduler pod. Select the scheduler image published for the
    /// specified Ballista release.
    pub scheduler_image: String,
    /// Container image used by executor pods. Select the executor image published for the
    /// specified Ballista release when provisioning the cluster.
    pub executor_image: String,
    /// Select the workspace ArtifactStore named `default` for distributed inputs and outputs.
    /// The store must be ready before the cluster can use it.
    pub artifact_store_ref: LocalObjectReference,
    /// Number of executor pods when the cluster is active. Choose more executors at
    /// provisioning time for workloads with more parallel work.
    pub executor_replicas: i32,
    /// Target number of query partitions. Choose enough partitions to distribute work across
    /// active executors while avoiding excessive small tasks.
    pub target_partitions: i32,
    /// Bounds simultaneous producing workloads. Match the Ballista concurrency setting in the
    /// workspace execution policy so both enforce the same limit.
    pub max_concurrent_producers: i32,
    /// Sets execution slots, memory pool size, and Kubernetes resources for each executor. Size
    /// one executor before selecting how many replicas to run.
    pub executor: BallistaExecutorSpec,
    /// Sets Kubernetes resource requests and limits for the Ballista scheduler. Size the
    /// scheduler separately from the executors that process partitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduler_resources: Option<ResourceRequirements>,
    /// Sets Kubernetes resource requests and limits for the Ballista readiness probe. Adjust
    /// these when the probe itself cannot be scheduled or lacks resources for its test query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_resources: Option<ResourceRequirements>,
}

/// Omitted capacity preserves fixed, always-on operation.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BallistaCapacityMode {
    #[default]
    AlwaysOn,
    OnDemand,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaCapacitySpec {
    /// AlwaysOn keeps the scheduler and executors running. OnDemand starts them for admitted
    /// work and drains them after idle time.
    #[serde(default)]
    pub mode: BallistaCapacityMode,
    /// Idle period before an on-demand cluster drains. Use a longer interval for bursts of work
    /// to reduce repeated cold starts.
    #[serde(default = "default_ballista_idle_timeout")]
    pub idle_timeout_seconds: u32,
}

fn default_ballista_idle_timeout() -> u32 {
    180
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaCapacityStatus {
    pub mode: BallistaCapacityMode,
    pub phase: String,
    pub epoch: u64,
    pub admission_open: bool,
    pub desired_scheduler_replicas: i32,
    pub desired_executor_replicas: i32,
    pub observed_scheduler_pods: u32,
    pub observed_executor_pods: u32,
    pub active_demand: u32,
    pub reservations: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_since: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BallistaClusterPhase {
    Idle,
    Starting,
    Draining,
    Pending,
    Provisioning,
    Probing,
    Ready,
    Degraded,
    Deleting,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkloadReadiness {
    pub deployment_generation: i64,
    pub ready_replicas: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_executors: Option<i32>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaEndpoints {
    pub workflow_grpc: String,
    pub workflow_rest: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaClusterStatus {
    /// Reported compute capacity for this cluster. Inspect it when a distributed workload waits
    /// for executors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<BallistaCapacityStatus>,
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<BallistaClusterPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Policy revision used for this execution. Inspect it to trace the rules applied to the
    /// workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_ref: Option<PolicyReference>,
    /// Observed scheduler information. Inspect it when executors or distributed queries cannot
    /// connect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduler: Option<WorkloadReadiness>,
    /// Observed executor information. Compare it with the requested executor pool when
    /// diagnosing cluster capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executors: Option<WorkloadReadiness>,
    /// Service endpoints reported for the cluster. Inspect these addresses when diagnosing
    /// scheduler or executor connectivity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoints: Option<BallistaEndpoints>,
    /// Time of the last recorded probe. Use it to judge how recent the reported capabilities or
    /// readiness are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_probe_time: Option<String>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TableFormat {
    #[default]
    Parquet,
    Csv,
    Tsv,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum DiscoveryMode {
    VersionedPrefix,
    Files,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableDiscovery {
    pub mode: DiscoveryMode,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ready_object_suffix: String,
}

impl Default for TableDiscovery {
    fn default() -> Self {
        Self {
            mode: DiscoveryMode::Files,
            include: Vec::new(),
            exclude: Vec::new(),
            ready_object_suffix: String::new(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BigQueryTableSource {
    pub dataset: String,
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_restriction: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_fields: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PhysicalType {
    Boolean,
    Int64,
    Float64,
    Utf8,
    TimestampNanosecondUtc,
    ListBoolean,
    ListInt64,
    ListUtf8,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SemanticType {
    Id,
    Timestamp,
    Numerical,
    Categorical,
    Text,
    Multicategorical,
    Ignored,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableColumn {
    /// Sets the output column name used by the key, mappings, and queries. Match the source
    /// field name for a direct read.
    pub name: String,
    /// Choose the output representation. Use `Utf8` for a string identifier or `Int64` for a
    /// 64-bit integer identifier.
    pub physical_type: PhysicalType,
    /// Choose the role of the column. `Id` marks an identifier, `Numerical` marks a
    /// measurement, and `Timestamp` marks a time.
    pub semantic_type: SemanticType,
    /// For a `Utf8` source that holds several categories in one string, set its separator to
    /// produce a `ListUtf8` multicategorical column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multicategorical_delimiter: Option<String>,
    /// Use `true` to include a supported column as a model feature. Use `false` when a column
    /// only identifies rows.
    pub feature: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum FeatureTimePolicy {
    RowEventTime,
    Static,
}

/// Choose a workspace connection, select data within it, and declare the columns and key that
/// identify its rows.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "Table",
    doc = "Identifies the data to read through a connection and defines the columns and key Prokrust uses for those rows.",
    plural = "tables",
    namespaced,
    status = "TableStatus",
    printcolumn(
        name = "Accepted",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Accepted')].status"
    ),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.columns.exists_one(c, c.name == self.primaryKey && c.semanticType == 'Id')"
)]
#[x_kube(
    validation = "(self.featureTimePolicy == 'RowEventTime' && has(self.eventTime) && self.columns.exists_one(c, c.name == self.eventTime && c.semanticType == 'Timestamp')) || (self.featureTimePolicy == 'Static' && !has(self.eventTime))"
)]
#[x_kube(
    validation = "self.columns.all(c, !(c.feature && c.semanticType == 'Categorical' && c.physicalType == 'Float64'))"
)]
#[x_kube(
    validation = "!has(self.candidateEndTime) || self.columns.exists_one(c, c.name == self.candidateEndTime && c.semanticType == 'Timestamp' && c.physicalType == 'TimestampNanosecondUtc')"
)]
#[x_kube(
    validation = "self.columns.all(c, !has(c.multicategoricalDelimiter) || (c.semanticType == 'Multicategorical' && c.physicalType == 'ListUtf8' && size(c.multicategoricalDelimiter) > 0 && size(c.multicategoricalDelimiter) <= 64))"
)]
#[x_kube(
    validation = "self.columns.all(c, (c.semanticType == 'Id' && c.physicalType in ['Int64', 'Utf8']) || (c.semanticType == 'Timestamp' && c.physicalType == 'TimestampNanosecondUtc') || (c.semanticType == 'Numerical' && c.physicalType in ['Int64', 'Float64']) || (c.semanticType == 'Categorical' && c.physicalType in ['Boolean', 'Int64', 'Float64', 'Utf8']) || (c.semanticType == 'Text' && c.physicalType == 'Utf8') || (c.semanticType == 'Multicategorical' && c.physicalType in ['ListBoolean', 'ListInt64', 'ListUtf8']) || c.semanticType == 'Ignored')"
)]
pub struct TableSpec {
    /// Selects the connection for access and the data to read through it.
    pub source: crate::TableSource,
    /// Set parsing and conversion rules when the source needs them. Omit this section for
    /// strictly typed Parquet columns that already match the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingestion: Option<crate::TableIngestion>,
    /// Declare the columns the table exposes. Add a column when a query, relation, or model
    /// needs its values.
    #[x_kube(merge_strategy = ListMerge::Map(vec!["name".into()]))]
    pub columns: Vec<TableColumn>,
    /// Name the unique, non-null `Id` column that identifies a row. For order lines, use a line
    /// identifier when the order identifier repeats.
    pub primary_key: String,
    /// For `RowEventTime`, name the declared UTC timestamp column that determines row
    /// availability. Omit for `Static`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_time: Option<String>,
    /// Name a UTC timestamp column when a link candidate stops being available at a known
    /// time. Omit it for open-ended availability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_end_time: Option<String>,
    /// Choose `RowEventTime` to filter rows by their event times for point-in-time queries.
    /// Choose `Static` for time-independent features.
    pub feature_time_policy: FeatureTimePolicy,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<DefinitionPhase>,
    /// Digest of the interpreted definition. Check readiness and generation before using it to
    /// pin a dependent resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// Published Table definition for the ready generation. It records the source identity and
    /// schema used to interpret the rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactReference>,
    /// Retains the last successful definition when available. Check its generation and digest
    /// before using that artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_ready: Option<PreviousReady>,
    /// Time of the most recent reconciliation, when reported. Use the observed generation to
    /// check whether it covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconcile_time: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum SnapshotSourceMode {
    ResolveCurrent,
    Manifest,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(self.mode == 'ResolveCurrent' && !has(self.key) && !has(self.versionId) && !has(self.etag) && !has(self.sizeBytes) && !has(self.digest)) || (self.mode == 'Manifest' && has(self.key) && (has(self.versionId) || has(self.etag)) && has(self.sizeBytes) && self.sizeBytes > 0 && has(self.digest))"
)]
pub struct SnapshotSource {
    /// Use `ResolveCurrent` for a connector snapshot. `Manifest` describes a pinned source
    /// manifest in the resource schema. Connector snapshot builds require `ResolveCurrent`.
    pub mode: SnapshotSourceMode,
    /// For `Manifest`, use the object key of the selected source manifest so the reader can
    /// locate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// For a versioned manifest object, supply its exact storage version. The schema requires a
    /// version ID or ETag in `Manifest` mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// Supply the manifest object's ETag when using it to identify the intended object
    /// revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// For `Manifest`, use the byte length of the manifest object. The value lets the reader
    /// check the object it receives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<i64>,
    /// For `Manifest`, supply the digest of the manifest contents to detect a different object
    /// at the same key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.completeThrough.endsWith('Z') && timestamp(self.completeThrough) == timestamp(self.completeThrough)"
)]
#[x_kube(
    validation = "!has(self.completeFrom) || (self.completeFrom.endsWith('Z') && timestamp(self.completeFrom) < timestamp(self.completeThrough))"
)]
pub struct Coverage {
    /// Supply the UTC start when you know the earliest time with complete source data. Use it
    /// to bound historical queries.
    pub complete_from: Option<String>,
    /// Supply the latest UTC time through which the source is complete. Use the upstream
    /// completeness guarantee when selecting this bound.
    pub complete_through: String,
}

/// Pin the Table definition and specify the time range for which the source is complete.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "TableSnapshot",
    doc = "Identifies a snapshot of one table and records the build that materializes it.",
    plural = "tablesnapshots",
    namespaced,
    status = "crate::SnapshotStatus",
    validation = "self.spec == oldSelf.spec",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.publication) || (has(self.status) && has(self.status.publication) && self.status.publication == oldSelf.status.publication)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.sourceSelection) || (has(self.status) && has(self.status.sourceSelection) && self.status.sourceSelection == oldSelf.status.sourceSelection)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.sourceResolution) || (has(self.status) && has(self.status.sourceResolution) && self.status.sourceResolution == oldSelf.status.sourceResolution)",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableSnapshotSpec {
    /// Defines the immutable inputs for this table snapshot. Create a new snapshot for a
    /// different source selection or coverage interval.
    pub data: TableSnapshotData,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TableSnapshotData {
    /// Pins the workspace Table whose source and schema the snapshot will use.
    pub table_ref: PinnedResourceReference,
    /// Use the selected Table's semantic digest to check that the build uses the intended table
    /// definition.
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub expected_table_digest: String,
    /// Specifies how to resolve the source input for this snapshot. Manifest identity fields
    /// belong to `Manifest` mode.
    pub source: SnapshotSource,
    /// Declares the period for which the source is complete. Use upstream evidence to choose
    /// the bounds. A maximum event timestamp alone cannot establish completeness.
    pub coverage: Coverage,
}

/// Associates one graph-local alias with a Table in the graph's workspace.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphTable {
    /// Selects the Table for this alias. Set `name` to the Table's Kubernetes name.
    pub table_ref: LocalObjectReference,
}

/// Identifies the table and column at one end of a graph relation.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RelationEndpoint {
    /// Alias from `spec.tables` for this end of the relation.
    pub table: String,
    /// Name of an `Id` column in the aliased table. Use its foreign key at the source
    /// and its primary key at the destination. Both columns must have the same physical type.
    pub column: String,
}

/// Controls how a graph snapshot handles a source key with no matching destination row.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum MissingDestinationPolicy {
    Warning,
    Error,
}

/// A directed relationship between rows in two graph tables.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphRelation {
    /// Unique relation name within the graph. Use different names for different roles,
    /// such as billing customer and delivery customer.
    pub name: String,
    /// Table alias and foreign-key column that refer to a destination row.
    /// For an order-to-customer relation, select the customer identifier in the orders table.
    pub source: RelationEndpoint,
    /// Table alias and primary-key column to match against the source value.
    /// For an order-to-customer relation, select the primary key of the customers table.
    pub destination: RelationEndpoint,
    /// Use `Error` to fail the graph snapshot build on an unmatched non-null key.
    /// Use `Warning` to allow the build to continue and report the missing matches.
    pub missing_destination: MissingDestinationPolicy,
}

/// Selects workspace Tables by alias and defines the relations between their rows.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "Graph",
    doc = "A Graph defines the tables and relationships that a query or graph snapshot can use.",
    plural = "graphs",
    namespaced,
    status = "GraphStatus",
    printcolumn(
        name = "Accepted",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Accepted')].status"
    ),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.relations.all(r, r.source.column != '' && r.destination.column != '' && r.source.table in self.tables && r.destination.table in self.tables)"
)]
pub struct GraphSpec {
    /// Maps graph-local aliases to workspace Tables. Use these aliases in relation endpoints and queries.
    pub tables: BTreeMap<String, GraphTable>,
    /// Defines the links between tables. Add a relation when one table holds an identifier for a row
    /// in another, such as an order's customer identifier.
    #[x_kube(merge_strategy = ListMerge::Map(vec!["name".into()]))]
    pub relations: Vec<GraphRelation>,
}

/// Reports validation, dependency resolution, and publication of the graph definition.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphStatus {
    /// Graph generation that the operator evaluated. Compare it with `metadata.generation`
    /// before using the reported result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Overall state of the graph definition. Inspect conditions and diagnostics to learn
    /// why publication is blocked or the definition is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<DefinitionPhase>,
    /// When the graph is ready, identifies the definition with its resolved table revisions.
    /// Use the digest with the generation when checking the graph inputs of a snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    /// Compare each condition's `observedGeneration` with `metadata.generation`. If the condition
    /// is absent or reports an older generation, its current result is still pending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Details of validation or reconciliation errors. Inspect the code, message, and field
    /// to locate the cause of an unsuccessful generation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// References the published graph definition JSON for a ready generation.
    /// A GraphSnapshot publishes the materialized graph data separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactReference>,
    /// Retains the generation, digest, and artifact of the last successful definition when available.
    /// Check its generation before using it after a failed reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_ready: Option<PreviousReady>,
    /// Time of the last reconciliation, when reported. Use `observedGeneration` to check freshness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconcile_time: Option<String>,
}

/// Pin a Graph definition and the published table snapshots that will supply its data. Use one
/// table snapshot per graph alias.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "data.prokrust.ai",
    version = "v1beta1",
    kind = "GraphSnapshot",
    doc = "Identifies a snapshot of a graph and records the build that materializes it.",
    plural = "graphsnapshots",
    namespaced,
    status = "crate::SnapshotStatus",
    validation = "self.spec == oldSelf.spec",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.publication) || (has(self.status) && has(self.status.publication) && self.status.publication == oldSelf.status.publication)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.sourceSelection) || (has(self.status) && has(self.status.sourceSelection) && self.status.sourceSelection == oldSelf.status.sourceSelection)",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.sourceResolution) || (has(self.status) && has(self.status.sourceResolution) && self.status.sourceResolution == oldSelf.status.sourceResolution)",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphSnapshotSpec {
    /// Defines the immutable inputs and formats for this graph snapshot. Create a new snapshot
    /// to use different input data.
    pub data: GraphSnapshotData,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.formatVersion == 'prokrust.graph/v2' && self.samplerVersion == 'prokrust.sampler/v1'"
)]
pub struct GraphSnapshotData {
    /// Pins the Graph resource and revision used to resolve table aliases and relations.
    pub graph_ref: PinnedResourceReference,
    /// Use the selected Graph's semantic digest. The snapshot uses it to verify the expected
    /// graph definition.
    #[x_kube(validation = "self.matches('^sha256:[0-9a-f]{64}$')")]
    pub expected_graph_digest: String,
    /// Choose one published TableSnapshot for each graph table alias. Use a different
    /// publication when you need different source data.
    pub table_snapshots: BTreeMap<String, crate::PublishedSnapshotReference>,
    /// Identifies the graph artifact format. This API requires `prokrust.graph/v2`.
    pub format_version: String,
    /// Identifies the graph sampling algorithm version. This API requires
    /// `prokrust.sampler/v1`.
    pub sampler_version: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum QueryMode {
    Static,
    Temporal,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PredictionTask {
    Regression,
    BinaryClassification,
    MulticlassClassification,
    MultilabelClassification,
    CategoryRanking,
    StaticLinkPrediction,
    TemporalLinkPrediction,
    Forecast,
}

impl PredictionTask {
    /// Tasks whose native evaluation ranks categories or candidate links at the query's TOP K.
    pub fn supports_ranking_metrics(&self) -> bool {
        matches!(
            self,
            Self::CategoryRanking | Self::StaticLinkPrediction | Self::TemporalLinkPrediction
        )
    }
}

/// Bind a PQL query to the workspace graph whose aliases the query uses.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "PredictionQuery",
    doc = "Defines a predictive query in PQL against a graph.",
    plural = "predictionqueries",
    namespaced,
    status = "PredictionQueryStatus",
    printcolumn(
        name = "Accepted",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Accepted')].status"
    ),
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictionQuerySpec {
    /// Select the graph that supplies the tables and relations available to the query.
    pub graph_ref: LocalObjectReference,
    /// Write the predictive query in PQL. Change it to select another target, population, or
    /// prediction task.
    pub pql: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictionQueryStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<DefinitionPhase>,
    /// Digest of the interpreted definition. Check readiness and generation before using it to
    /// pin a dependent resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Controller findings about this resource. Use the message and field, when available, to
    /// locate a validation or execution problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// Published query definition. Inspect it to identify the validated query used by training
    /// and prediction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactReference>,
    /// Retains the last successful definition when available. Check its generation and digest
    /// before using that artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_ready: Option<PreviousReady>,
    /// Time of the most recent reconciliation, when reported. Use the observed generation to
    /// check whether it covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconcile_time: Option<String>,
    /// Normalized query text produced by validation. Inspect it when comparing equivalent query
    /// definitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_pql: Option<String>,
    /// Static or temporal query mode determined during validation. Inspect it to check the time
    /// semantics used for this query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<QueryMode>,
    /// Prediction task inferred from the query. Inspect it when selecting a compatible training
    /// configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<PredictionTask>,
    /// Identifies the graph definition used to validate the query. Compare it when determining
    /// whether a graph revision changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_digest: Option<String>,
    /// Validated representation of the parsed PQL query. Inspect it when diagnosing how
    /// Prokrust interpreted the query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalized_ast: Option<ArtifactReference>,
    /// Versioned task descriptor, published only after successful analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_descriptor: Option<ArtifactReference>,
}

/// Generate observations at regular intervals or at the times of recorded events.
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "has(self.step) != has(self.event)")]
pub struct TrainingAnchors {
    /// Inclusive beginning of the observation range as an RFC 3339 timestamp.
    pub start: String,
    /// Exclusive end of the observation range. Keep each future target window within
    /// complete source coverage.
    pub end: String,
    /// Use a positive interval in minutes, hours, days or months, such as 30d.
    /// Omit when selecting observations from events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^0*[1-9][0-9]*(m|h|d|mo)$"))]
    pub step: Option<String>,
    /// Select one observation per distinct entity and event time instead of using a step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<TrainingAnchorEvent>,
}

/// Select the source of decision times and the relationship to the query entity.
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "!self.entityRelation.endsWith('__reverse')")]
pub struct TrainingAnchorEvent {
    /// Alias in the query Graph of a table with a primary key and row event time.
    #[schemars(pattern(r"^[a-z0-9_-]+$"), length(min = 1, max = 63))]
    pub table: String,
    /// Name of the forward Graph relation from the event table to the query's root table.
    #[schemars(pattern(r"^[a-z0-9_-]+$"), length(min = 1, max = 63))]
    pub entity_relation: String,
}

/// Control whether past links on the predicted relation can inform a prediction.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TargetRelationVisibility {
    Masked,
    HistoricalOnly,
}

/// Controls which links the model can sample in both directions.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RelationVisibility {
    /// Masked excludes the predicted relation. HistoricalOnly permits links known by
    /// the observation time for temporal link prediction with a strictly future target.
    pub target_relation: TargetRelationVisibility,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum SplitType {
    TemporalRatio,
    HashRatio,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.train >= 0.0 && self.validation >= 0.0 && self.test >= 0.0 && self.train + self.validation + self.test == 1.0"
)]
pub struct TrainingSplit {
    /// Use TemporalRatio for time-ordered examples or HashRatio for a static task.
    #[serde(rename = "type")]
    pub type_: SplitType,
    /// Set the fraction of examples used to fit the model. Increase it when the holdout sets
    /// remain large enough.
    pub train: f64,
    /// Set the fraction reserved for model selection and validation metrics.
    pub validation: f64,
    /// Set the fraction held out for final evaluation. Keep these examples separate from
    /// checkpoint selection.
    pub test: f64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ModelFamily {
    #[default]
    HeteroCountTimeV2,
    /// Fit separate repeat, discovery and seasonality signals for historical temporal links.
    IndependentTemporalV1,
    /// Fit temporal experts with factorized discovery and exhaustive CPU ranking.
    IndependentTemporalV2,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TemporalStrategy {
    Uniform,
    Last,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ValidationMetric {
    TaskLoss,
    Mae,
    NdcgAtK,
    RecallAtK,
}

impl ValidationMetric {
    /// Whether choosing a checkpoint requires scoring the full ranking at validation time.
    pub fn is_ranking(&self) -> bool {
        matches!(self, Self::NdcgAtK | Self::RecallAtK)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingEdgeFanout {
    /// Use the graph edge type ID for this entry. IDs start at zero and must appear in order
    /// without gaps.
    pub edge_type_id: u32,
    /// Supply one count per layer for this edge type. Use smaller positive counts to sample
    /// fewer neighbors from a dense relation.
    pub fanout: Vec<i32>,
}

/// How training selects alternatives to the observed candidates for each link.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LinkNegativeSampling {
    #[default]
    Uniform,
    MixedHard,
    UniformEligible,
    Stratified,
}

/// Version of the additional source–candidate inputs used for fitting and prediction.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LinkPairFeatures {
    HistoryV1,
}

/// Objective used to fit the scores of temporal links.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum LinkTrainingLoss {
    #[default]
    BinaryCrossEntropyWithLogits,
    BprWithBce,
}

/// One expert's strength. Zero switches the corresponding signal off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpertStrength(f64);

// The private constructor and checked deserializer exclude NaN and infinities.
impl Eq for ExpertStrength {}
impl Serialize for ExpertStrength {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0 == 0.0 || self.0 == 1.0 {
            serializer.serialize_u8(self.0 as u8)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

impl Default for ExpertStrength {
    fn default() -> Self {
        Self(1.0)
    }
}

impl TryFrom<f64> for ExpertStrength {
    type Error = &'static str;
    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if !(0.0..=1.0).contains(&value) || (value > 0.0 && (value as f32) == 0.0) {
            return Err(
                "expert strength must be a number between zero and one representable by the scorer",
            );
        }
        Ok(Self(if value == 0.0 { 0.0 } else { value }))
    }
}
impl<'de> Deserialize<'de> for ExpertStrength {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::try_from(f64::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

fn present_value<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Partial expert strengths for a single batch prediction. Omit individual strengths
/// to inherit the trained settings. An expert trained at zero must stay disabled.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[x_kube(validation = "has(self.repeat) || has(self.discovery) || has(self.seasonality)")]
#[x_kube(
    validation = "!has(self.repeat) || !has(self.discovery) || self.repeat > 0.0 || self.discovery > 0.0"
)]
pub struct ExpertOverrides {
    /// Multiply the learned odds of previously linked pairs relative to first-time links.
    /// Zero restricts results to first-time links.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub repeat: Option<ExpertStrength>,
    /// Multiply the learned odds of first-time links relative to previously linked pairs.
    /// Zero restricts results to previously linked pairs.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub discovery: Option<ExpertStrength>,
    /// Scale the learned share of the seasonal score. Zero disables the seasonal signal.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub seasonality: Option<ExpertStrength>,
}
impl ExpertOverrides {
    /// Validate the partial request before resolving the selected model.
    pub fn validate(&self) -> Result<(), &'static str> {
        if *self == Self::default() {
            return Err("supply at least one expert override");
        }
        if self.repeat.is_some_and(|x| x.0 == 0.0) && self.discovery.is_some_and(|x| x.0 == 0.0) {
            return Err("repeat and discovery cannot both be zero");
        }
        Ok(())
    }
}

/// Supply at least one fractional strength to select the temporal mixture. Other
/// strengths default to one. Positive repeat and discovery strengths change the
/// odds between groups while preserving each specialist's score. The independent
/// advanced feature scales use thousandths.
/// Without any strengths the existing HistoryV1 profile stays in effect.
#[derive(Clone, Copy, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "!has(self.repeatWeight) || !has(self.discoveryWeight) || self.repeatWeight > 0 || self.discoveryWeight > 0"
)]
#[x_kube(
    validation = "!has(self.repeat) || !has(self.discovery) || self.repeat > 0.0 || self.discovery > 0.0"
)]
pub struct LinkExpertsV1 {
    /// Multiply the learned odds of previously linked pairs relative to first-time links.
    /// Zero restricts results to first-time links.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub repeat: Option<ExpertStrength>,
    /// Multiply the learned odds of first-time links relative to previously linked pairs.
    /// Zero restricts results to previously linked pairs.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub discovery: Option<ExpertStrength>,
    /// Scale the learned share of the seasonal score. Zero disables the seasonal signal.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub seasonality: Option<ExpertStrength>,
    /// Scale all expert features for previously observed pairs. Zero disables that adjustment.
    #[serde(default = "unit_expert_scale")]
    #[schemars(range(min = 0, max = 4000))]
    pub repeat_weight: u32,
    /// Scale all expert features for unseen pairs. Zero disables that adjustment.
    #[serde(default = "unit_expert_scale")]
    #[schemars(range(min = 0, max = 4000))]
    pub discovery_weight: u32,
    /// Scale the source's historical propensity for new links and its recent change.
    #[serde(default = "unit_expert_scale")]
    #[schemars(range(min = 0, max = 4000))]
    pub context_weight: u32,
    /// Scale affinity and new-link propensity from similar sources. Zero removes both peer signals.
    #[serde(default = "unit_expert_scale")]
    #[schemars(range(min = 0, max = 4000))]
    pub peer_weight: u32,
    /// Scale the recency timescale relative to the forecast horizon. Use larger values for longer memory.
    #[serde(default = "unit_expert_scale")]
    #[schemars(range(min = 1, max = 4000))]
    pub recency_scale: u32,
}

fn unit_expert_scale() -> u32 {
    1000
}

impl Default for LinkExpertsV1 {
    fn default() -> Self {
        Self {
            repeat: None,
            discovery: None,
            seasonality: None,
            repeat_weight: unit_expert_scale(),
            discovery_weight: unit_expert_scale(),
            context_weight: unit_expert_scale(),
            peer_weight: unit_expert_scale(),
            recency_scale: unit_expert_scale(),
        }
    }
}

impl LinkExpertsV1 {
    /// Whether the profile explicitly selects the three-expert scorer.
    pub fn is_mixture(&self) -> bool {
        self.repeat.is_some() || self.discovery.is_some() || self.seasonality.is_some()
    }

    /// Reachable classes for this profile, independent of soft reweighting.
    pub fn eligibility(&self) -> (bool, bool) {
        (
            self.repeat.unwrap_or_default().0 > 0.0,
            self.discovery.unwrap_or_default().0 > 0.0,
        )
    }
    /// Check the per-run settings before reserving resources for a trial.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.eligibility() == (false, false) {
            return Err("repeat and discovery cannot both be zero");
        }
        if self.repeat_weight == 0 && self.discovery_weight == 0 {
            return Err("at least one of repeatWeight or discoveryWeight must be positive");
        }
        if self.repeat_weight > 4000
            || self.discovery_weight > 4000
            || self.context_weight > 4000
            || self.peer_weight > 4000
            || !(1..=4000).contains(&self.recency_scale)
        {
            return Err("expert weights must be 0 through 4000 and recencyScale 1 through 4000");
        }
        Ok(())
    }
}

/// Optional training controls for temporal link prediction.
#[derive(Clone, Debug, Default, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(has(self.negativeSampling) && self.negativeSampling == 'MixedHard') == has(self.hardPoolSize)"
)]
#[x_kube(
    validation = "!has(self.pairFeatures) || (has(self.negativeSampling) && self.negativeSampling in ['UniformEligible', 'Stratified']) || (has(self.experts) && (has(self.experts.repeat) || has(self.experts.discovery) || has(self.experts.seasonality)))"
)]
#[x_kube(
    validation = "!has(self.experts) || ((has(self.experts.repeat) || has(self.experts.discovery) || has(self.experts.seasonality)) ? ((!has(self.excludeSeen) || !self.excludeSeen) && (!has(self.negativeSampling) || self.negativeSampling in ['Uniform','UniformEligible'])) : has(self.pairFeatures))"
)]
#[x_kube(
    validation = "!has(self.excludeSeen) || !self.excludeSeen || !has(self.negativeSampling) || self.negativeSampling in ['Uniform', 'UniformEligible']"
)]
pub struct LinkTraining {
    /// Legacy first-time-only filter for a graph or HistoryV1 model. Exclude previously
    /// linked pairs from training, evaluation and predictions. Requires HistoricalOnly
    /// with Uniform (default) or UniformEligible. Use UniformEligible for HistoryV1.
    /// For the temporal mixture, set experts.repeat to zero and omit this filter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_seen: bool,
    /// Omit to train with BinaryCrossEntropyWithLogits. BprWithBce adds a pairwise
    /// ranking loss for positive and negative candidates at the same observation.
    /// It requires NdcgAtK or RecallAtK for checkpoint selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss: Option<LinkTrainingLoss>,
    /// Uniform (default) excludes prior links except for the temporal mixture, where it
    /// behaves as UniformEligible. MixedHard uses the previous checkpoint after warmup
    /// to mine about half the negatives on nonempty rows. UniformEligible samples all
    /// non-targets that pass the model's eligibility restrictions.
    /// Stratified balances previously linked and
    /// unseen non-targets. Both latter options require HistoricalOnly and a fully
    /// observed future window in which links can recur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative_sampling: Option<LinkNegativeSampling>,
    /// Number of eligible candidates to consider for each hard negative, from 2 through 32.
    /// Supply only with MixedHard. Larger pools require more scoring work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 2, max = 32))]
    pub hard_pool_size: Option<u32>,
    /// HistoryV1 adds the count and recency of facts available for the source and
    /// candidate by each cutoff. Use UniformEligible or Stratified without a mixture.
    /// Temporal mixtures already include history and can omit this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_features: Option<LinkPairFeatures>,
    /// Set repeat, discovery or seasonality from zero to one to enable temporal experts.
    /// Use HistoricalOnly and omit the sampler for uniform eligible sampling. Profiles
    /// with only integer feature scales retain the earlier HistoryV1 behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experts: Option<LinkExpertsV1>,
}

impl LinkTraining {
    /// Whether the training policy selects the fractional temporal mixture.
    pub fn is_mixture(&self) -> bool {
        self.experts.as_ref().is_some_and(LinkExpertsV1::is_mixture)
    }

    /// Whether repeat and first-time links remain eligible, respectively.
    pub fn eligibility(&self) -> (bool, bool) {
        if self.exclude_seen {
            (false, true)
        } else {
            self.experts
                .as_ref()
                .map_or((true, true), LinkExpertsV1::eligibility)
        }
    }
    fn uses_historical_negatives(&self) -> bool {
        matches!(
            self.negative_sampling,
            Some(LinkNegativeSampling::UniformEligible | LinkNegativeSampling::Stratified)
        )
    }

    /// Validate the policy and require an explicit opt-in to visible target history.
    pub fn validate_for_visibility(
        &self,
        visibility: Option<&RelationVisibility>,
    ) -> Result<(), &'static str> {
        self.validate()?;
        if (self.is_mixture() || self.exclude_seen || self.uses_historical_negatives())
            && !visibility
                .is_some_and(|v| v.target_relation == TargetRelationVisibility::HistoricalOnly)
        {
            return Err(
                "expert strengths, excludeSeen, UniformEligible and Stratified require relationVisibility.targetRelation HistoricalOnly",
            );
        }
        Ok(())
    }

    /// Check the metric used to select the checkpoint for an individual run.
    pub fn validate_checkpoint(
        &self,
        metric: Option<&ValidationMetric>,
    ) -> Result<(), &'static str> {
        if self.loss == Some(LinkTrainingLoss::BprWithBce)
            && !metric.is_some_and(ValidationMetric::is_ranking)
        {
            return Err("BprWithBce requires validationMetric NdcgAtK or RecallAtK");
        }
        Ok(())
    }

    /// Check the negative sampling settings before launching a training job.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.exclude_seen
            && !matches!(
                self.negative_sampling.unwrap_or_default(),
                LinkNegativeSampling::Uniform | LinkNegativeSampling::UniformEligible
            )
        {
            return Err("excludeSeen requires Uniform or UniformEligible negative sampling");
        }
        if let Some(experts) = self.experts {
            if self.is_mixture()
                && (self.exclude_seen
                    || !matches!(
                        self.negative_sampling.unwrap_or_default(),
                        LinkNegativeSampling::Uniform | LinkNegativeSampling::UniformEligible
                    ))
            {
                return Err(
                    "expert strengths require Uniform or UniformEligible and cannot be combined with excludeSeen",
                );
            }
            if !self.is_mixture() && self.pair_features != Some(LinkPairFeatures::HistoryV1) {
                return Err("experts require HistoryV1 pairFeatures");
            }
            experts.validate()?;
        }
        if !self.is_mixture() && self.pair_features.is_some() && !self.uses_historical_negatives() {
            return Err("HistoryV1 requires UniformEligible or Stratified negative sampling");
        }
        match (
            self.negative_sampling.unwrap_or_default(),
            self.hard_pool_size,
        ) {
            (LinkNegativeSampling::MixedHard, Some(2..=32)) => Ok(()),
            (LinkNegativeSampling::MixedHard, _) => {
                Err("MixedHard requires hardPoolSize between 2 and 32")
            }
            (_, None) => Ok(()),
            (_, Some(_)) => Err("hardPoolSize requires MixedHard negative sampling"),
        }
    }
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "!has(self.linkTraining) || !has(self.linkTraining.negativeSampling) || !(self.linkTraining.negativeSampling in ['UniformEligible', 'Stratified']) || (has(self.relationVisibility) && self.relationVisibility.targetRelation == 'HistoricalOnly')"
)]
#[x_kube(
    validation = "!has(self.linkTraining) || !has(self.linkTraining.excludeSeen) || !self.linkTraining.excludeSeen || (has(self.relationVisibility) && self.relationVisibility.targetRelation == 'HistoricalOnly')"
)]
#[x_kube(
    validation = "!has(self.linkTraining) || !has(self.linkTraining.experts) || (has(self.relationVisibility) && self.relationVisibility.targetRelation == 'HistoricalOnly')"
)]
#[x_kube(
    validation = "!has(self.family) || !(self.family in ['IndependentTemporalV1', 'IndependentTemporalV2']) || (has(self.linkTraining) && has(self.linkTraining.experts) && (has(self.linkTraining.experts.repeat) || has(self.linkTraining.experts.discovery) || has(self.linkTraining.experts.seasonality)) && (!has(self.linkTraining.loss) || self.linkTraining.loss != 'BprWithBce') && has(self.validationMetric) && self.validationMetric == 'NdcgAtK' && !has(self.validationIntervalSteps))"
)]
pub struct TrainingModel {
    /// Configure temporal link prediction with scheduled or event anchors.
    /// Omit to preserve the default uniform sampling and binary cross-entropy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_training: Option<LinkTraining>,
    /// Control access to earlier links on the target relation. Omit to keep it masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_visibility: Option<RelationVisibility>,
    /// Omit to use HeteroCountTimeV2 on CPU or CUDA. Choose IndependentTemporalV2
    /// for factorized discovery and exhaustive ranking on CPU. Omit GPU requests
    /// and limits for V2. Choose IndependentTemporalV1 for dense discovery on CPU
    /// or CUDA. For V1 CUDA, request and limit nvidia.com/gpu to "1", use one
    /// CPU worker and keep discovery positive (default one).
    /// Both independent families require temporal anchors, HistoricalOnly,
    /// at least one expert strength and NdcgAtK. Omit validationIntervalSteps,
    /// BprWithBce and hard-negative mining. Validation runs after the full fit.
    #[serde(default)]
    pub family: ModelFamily,
    /// Set the width of the hidden representations. A larger width needs more memory.
    pub hidden_dimension: i32,
    /// Set the number of graph hops. Use another layer to include more distant neighbors.
    pub layers: i32,
    /// Set the number of neighbors sampled at each hop. Supply one count per layer. Smaller
    /// counts reduce work.
    pub fanout: Vec<i32>,
    /// Set per-edge counts when relations need different sample sizes.
    /// Supply one entry for every graph edge type, in ascending ID order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout_by_edge: Option<Vec<TrainingEdgeFanout>>,
    /// Choose how to sample neighbors over time. Last favors the latest eligible neighbors.
    /// Uniform samples across eligible neighbors.
    pub temporal_strategy: TemporalStrategy,
    /// Choose checkpoints and stop training by this score. Omit to minimize TaskLoss.
    /// Choose Mae to minimize absolute error for regression, or NdcgAtK or RecallAtK
    /// to maximize ranking quality for category ranking and static or temporal link
    /// prediction. The query's TOP sets K. Ranking scores require full validation rankings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_metric: Option<ValidationMetric>,
    /// Validate after each multiple of this many optimizer steps across epochs, as well
    /// as at each epoch end. Omit to validate only at epoch ends. Smaller intervals can
    /// catch earlier checkpoints and increase evaluation cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub validation_interval_steps: Option<u64>,
    /// Require an improvement greater than this absolute difference in the selected score.
    /// Defaults to 0.000001 for TaskLoss and Mae, and zero for NdcgAtK and RecallAtK.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0))]
    pub early_stopping_min_delta: Option<f64>,
    /// Compute full ranking metrics at every validation check for category ranking or
    /// link prediction even when selecting by loss. Omit or set false to avoid these
    /// extra rankings unless the selected metric requires them. Final evaluation is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_ranking_metrics: Option<bool>,
    /// Set the dropout probability during training. Raise it when testing stronger
    /// regularization.
    pub dropout: f64,
    /// Set the optimizer step size. Try a smaller rate if training updates are unstable.
    pub learning_rate: f64,
    /// Set the number of examples per training batch. Reduce it if a batch exceeds available
    /// memory.
    pub batch_size: i32,
    /// Limit the number of passes over the training data. Raise the limit if validation
    /// performance still improves.
    pub max_epochs: i32,
    /// Stop after this many consecutive validation checks without sufficient improvement.
    /// Set zero to disable early stopping when policy allows it. With step-based validation,
    /// several checks may occur in one epoch.
    pub early_stopping_patience: i32,
}

impl TrainingModel {
    /// Check model-specific requirements shared by individual runs and study trials.
    /// The controller also checks the resolved query task before starting a run.
    pub fn validate_family(
        &self,
        resources: &ResourceRequirements,
        has_anchors: bool,
    ) -> Result<(), &'static str> {
        if self.family == ModelFamily::HeteroCountTimeV2 {
            return Ok(());
        }
        if !has_anchors
            || self.validation_metric != Some(ValidationMetric::NdcgAtK)
            || self.validation_interval_steps.is_some()
        {
            return Err(
                "Independent temporal ranking requires temporal anchors and NdcgAtK without validationIntervalSteps",
            );
        }
        let links = self
            .link_training
            .as_ref()
            .filter(|links| links.is_mixture())
            .ok_or("Independent temporal ranking requires explicit link expert strengths")?;
        if links.loss == Some(LinkTrainingLoss::BprWithBce) {
            return Err("Independent temporal ranking does not support BprWithBce");
        }
        let gpu = "nvidia.com/gpu";
        let request = resources.requests.get(gpu).map(String::as_str);
        let limit = resources
            .limits
            .as_ref()
            .and_then(|r| r.get(gpu))
            .map(String::as_str);
        match (request, limit) {
            (None, None) => {}
            _ if self.family == ModelFamily::IndependentTemporalV2 => {
                return Err(
                    "IndependentTemporalV2 requires CPU training. Omit nvidia.com/gpu requests and limits",
                );
            }
            (Some("1"), Some("1")) if links.eligibility().1 => {}
            (Some("1"), Some("1")) => {
                return Err("IndependentTemporalV1 GPU training requires positive discovery");
            }
            _ => return Err("IndependentTemporalV1 requires one GPU in both requests and limits"),
        }
        links.validate_for_visibility(self.relation_visibility.as_ref())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingForecastOverrides {
    /// Set the number of future time steps to predict. Increase it for a longer forecast
    /// horizon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast_length: Option<u32>,
    /// Choose how many prior time steps contribute lag features. Increase this value to include
    /// more history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lag_timesteps: Option<u32>,
    /// Enable year-over-year features when the time series has annual seasonality.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year_over_year: Option<bool>,
}

/// Choose the prediction query and graph snapshot. Set the model and evaluation parameters for
/// one training run.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "TrainingRun",
    doc = "Configures one training run for a query and graph snapshot and records its progress and results.",
    plural = "trainingruns",
    namespaced,
    status = "WorkflowOwnerStatus",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.outputs) || !has(oldSelf.status.outputs.model) || (has(self.status) && has(self.status.outputs) && has(self.status.outputs.model) && self.status.outputs.model == oldSelf.status.outputs.model)",
    validation = "self.spec == oldSelf.spec",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.model.layers == self.model.fanout.size()")]
#[x_kube(
    validation = "(has(self.anchors) && self.split.type == 'TemporalRatio') || (!has(self.anchors) && self.split.type == 'HashRatio')"
)]
#[x_kube(validation = "self.seed.matches('^(0|[1-9][0-9]*)$')")]
#[x_kube(validation = "!has(self.cpuWorkers) || (self.cpuWorkers >= 1 && self.cpuWorkers <= 64)")]
#[x_kube(
    validation = "!has(self.evaluationMode) || self.evaluationMode != 'ValidationOnly' || self.split.test > 0.0"
)]
#[x_kube(
    validation = "!has(self.forecast) || ((!has(self.forecast.forecastLength) || (self.forecast.forecastLength >= 1 && self.forecast.forecastLength <= 10000)) && (!has(self.forecast.lagTimesteps) || self.forecast.lagTimesteps >= 1))"
)]
#[x_kube(
    validation = "!has(self.model.relationVisibility) || self.model.relationVisibility.targetRelation == 'Masked' || has(self.anchors)"
)]
#[x_kube(validation = "!has(self.model.linkTraining) || has(self.anchors)")]
#[x_kube(
    validation = "!has(self.model.linkTraining) || !has(self.model.linkTraining.loss) || self.model.linkTraining.loss != 'BprWithBce' || (has(self.model.validationMetric) && self.model.validationMetric in ['NdcgAtK', 'RecallAtK'])"
)]
#[x_kube(
    validation = "!has(self.model.family) || self.model.family != 'IndependentTemporalV1' || (!('nvidia.com/gpu' in self.resources.requests) && (!has(self.resources.limits) || !('nvidia.com/gpu' in self.resources.limits))) || ('nvidia.com/gpu' in self.resources.requests && has(self.resources.limits) && 'nvidia.com/gpu' in self.resources.limits && self.resources.requests['nvidia.com/gpu'] == '1' && self.resources.limits['nvidia.com/gpu'] == '1' && (!has(self.cpuWorkers) || self.cpuWorkers == 1) && has(self.model.linkTraining) && has(self.model.linkTraining.experts) && (!has(self.model.linkTraining.experts.discovery) || self.model.linkTraining.experts.discovery > 0.0))"
)]
#[x_kube(
    validation = "!has(self.model.family) || self.model.family != 'IndependentTemporalV2' || (!('nvidia.com/gpu' in self.resources.requests) && (!has(self.resources.limits) || !('nvidia.com/gpu' in self.resources.limits)))"
)]
pub struct TrainingRunSpec {
    /// Selects an approved trainer template for training Pods. Use it when the run needs a
    /// particular node pool, such as nodes with the requested accelerators.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an approved materialization template for data preparation Pods. Use it when
    /// preparing training inputs needs a different node pool from model training.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialization_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Select the prediction query that defines the training task and target.
    pub query_ref: LocalObjectReference,
    /// Select the graph snapshot for this workload. Use a producer resource to consume its
    /// published output.
    pub graph_snapshot_source: crate::GraphSnapshotSource,
    /// For a temporal task, choose the times at which to build training examples. Omit for a
    /// static task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchors: Option<TrainingAnchors>,
    /// Divide the examples into training, validation, and test partitions. The three fractions
    /// must sum to one.
    pub split: TrainingSplit,
    /// Choose the model architecture, neighborhood sampling, and optimization settings for this
    /// training job.
    pub model: TrainingModel,
    /// Override forecast generation for this run. Omitted fields use query or runtime
    /// defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<TrainingForecastOverrides>,
    /// Set the random seed for the run. Reuse it for repeatable comparisons or vary it to test
    /// sensitivity.
    pub seed: String,
    /// Use Full for final evaluation. Use ValidationOnly for model selection when the test set
    /// must stay unscored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_mode: Option<TrainingEvaluationMode>,
    /// Size CPU training for the CPUs available to the pod. Omission uses one worker. For CUDA
    /// training, omit this field or set it to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_workers: Option<u32>,
    /// Set Kubernetes resource quantities for the training workload. Size them for this
    /// workload and the namespace quota.
    pub resources: ResourceRequirements,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TrainingEvaluationMode {
    Full,
    ValidationOnly,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingRunReference {
    /// Workspace name of the TrainingRun. Use the UID as well when identifying a specific trial
    /// or model producer.
    pub name: String,
    /// Kubernetes UID of that TrainingRun. Use it to detect a replacement with the same name.
    pub uid: String,
}

/// Identify the trained model artifact, the task it implements, and the exact training inputs
/// associated with it.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "Model",
    doc = "Identifies a trained model artifact and the training inputs and result associated with it.",
    plural = "models",
    namespaced,
    status = "ModelStatus",
    validation = "self.spec == oldSelf.spec",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.formatVersion in ['prokrust.model/v1', 'prokrust.model/v2']")]
pub struct ModelSpec {
    /// Identifies the TrainingRun that produced the model. Follow it to inspect the training
    /// job.
    pub training_run_ref: TrainingRunReference,
    /// Identifies the frozen training input. Compare it when tracing how the model was
    /// produced.
    pub training_input_digest: String,
    /// Identifies the training result that published the model. Use it to verify provenance.
    pub training_result_digest: String,
    /// The controller records the trained model artifact. Inspect it to locate or verify the
    /// published model.
    pub artifact: ArtifactReference,
    /// Identifies the training query. Compare it when checking the requested prediction task.
    pub query_digest: String,
    /// Records the graph definition digest from the training snapshot. Compare it when checking
    /// that a scoring graph has a compatible definition.
    pub graph_snapshot_digest: String,
    /// Identifies the task learned by the model. Inspect it to interpret predictions and
    /// metrics.
    pub task: PredictionTask,
    /// Identifies the model format used by the producer. Check it when diagnosing reader
    /// compatibility.
    pub format_version: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum ModelPhase {
    Pending,
    Ready,
    Corrupt,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LoadedModelIdentity {
    pub training_input_digest: String,
    pub training_result_digest: String,
    pub model_artifact_digest: String,
    pub graph_snapshot_digest: String,
    pub query_digest: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<ModelPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Time the operator verified the model artifact. Use it with the model conditions to check
    /// verification status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_verified_at: Option<String>,
    /// Identifies the training run that produced the model. Use it to trace the artifact to its
    /// producer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer_ref: Option<PinnedResourceReference>,
    /// Resolved model identity. Use it to verify which artifact and training inputs the model
    /// represents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_identity: Option<LoadedModelIdentity>,
    /// Exact query lineage retained with the controller-verified model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_query_ref: Option<PinnedResourceReference>,
    /// Diagnostics recorded for training. Inspect them to investigate the training inputs,
    /// evaluation, or model result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_diagnostics: Option<crate::TrainingDiagnosticsReference>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictionOutput {
    /// Configure an external write target when predictions must go to a source system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<PredictionDestination>,
    /// Choose Parquet for typed columnar output, or Csv or Tsv for a consumer that expects
    /// delimited text.
    pub format: TableFormat,
    /// Set the number of output partitions. Adjust it for the output size and downstream
    /// reader.
    pub partition_count: i32,
}

#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(self.type in ['S3', 'GCS'] && has(self.prefix) && self.prefix != '' && !has(self.dataset) && !has(self.table) && !has(self.writeMode)) || (self.type == 'BigQuery' && has(self.dataset) && self.dataset != '' && has(self.table) && self.table != '' && !has(self.prefix))"
)]
#[x_kube(
    validation = "(self.type == 'S3' && self.connectionRef.kind == 'S3Connection' && self.connectionRef.apiVersion == 'aws.sources.prokrust.ai/v1beta1') || (self.type == 'GCS' && self.connectionRef.kind == 'GCSConnection' && self.connectionRef.apiVersion == 'google.sources.prokrust.ai/v1beta1') || (self.type == 'BigQuery' && self.connectionRef.kind == 'BigQueryConnection' && self.connectionRef.apiVersion == 'google.sources.prokrust.ai/v1beta1')"
)]
#[x_kube(
    validation = "!has(self.stagingConnectionRef) || (self.type == 'BigQuery' && self.stagingConnectionRef.kind == 'GCSConnection' && self.stagingConnectionRef.apiVersion == 'google.sources.prokrust.ai/v1beta1')"
)]
pub struct PredictionDestination {
    /// Select S3 or GCS for object storage, or BigQuery for a destination table.
    #[serde(rename = "type")]
    pub type_: PredictionDestinationType,
    /// Select a connection in this workspace that can write to the destination.
    pub connection_ref: crate::ConnectorReference,
    /// For a BigQuery export with an S3 artifact store, select a workspace `GCSConnection`
    /// (`google.sources.prokrust.ai/v1beta1`) that can write the staging objects. A GCS
    /// artifact store can provide staging if you omit this reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging_connection_ref: Option<crate::ConnectorReference>,
    /// Choose the object key prefix under which to write the exported prediction files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// Choose the BigQuery dataset that contains the destination table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    /// Select the BigQuery table that should receive these predictions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// For BigQuery, omission uses WriteIfEmpty. Select Append to add rows or Overwrite to
    /// replace the contents. Both require explicit workspace policy permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_mode: Option<BigQueryWriteMode>,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PredictionDestinationType {
    S3,
    GCS,
    BigQuery,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum BigQueryWriteMode {
    #[default]
    WriteIfEmpty,
    Append,
    Overwrite,
}

/// Select a model, graph snapshot, and query. Set the population and destination for this batch
/// of predictions.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "PredictionRun",
    doc = "Runs a prediction query for a population using a model and graph snapshot, and records the output.",
    plural = "predictionruns",
    namespaced,
    status = "WorkflowOwnerStatus",
    validation = "self.spec == oldSelf.spec",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.output.partitionCount > 0")]
#[x_kube(validation = "!has(self.expertOverrides) || has(self.anchorTime)")]
pub struct PredictionRunSpec {
    /// Adjust trained expert strengths for this prediction. Omit to keep the model's
    /// strengths. Each supplied value must be between zero and one. Requires a temporal
    /// mixture model and cannot re-enable a signal trained at zero.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ExpertOverrides")]
    pub expert_overrides: Option<ExpertOverrides>,
    /// Selects an approved predictor template for batch inference Pods. Use it to place
    /// model execution on nodes with suitable memory or accelerators.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an approved materialization template for preparing prediction inputs. Use it
    /// when data preparation and inference need different nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialization_placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Select the model for this workload. Use a producer resource to consume its published
    /// output.
    pub model_source: crate::ModelSource,
    /// Select a compatible scoring query. Omit it to use the model’s training query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_ref: Option<LocalObjectReference>,
    /// Choose `AllEligible` to include rows with labels. Omission selects missing static
    /// labels for a static prediction task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub population: Option<PredictionPopulation>,
    /// Select the graph snapshot for this workload. Use a producer resource to consume its
    /// published output.
    pub graph_snapshot_source: crate::GraphSnapshotSource,
    /// Set the observation time for a temporal prediction. Use the point in time for which
    /// predictions are needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_time: Option<String>,
    /// Set the output representation, partition count, and optional external destination for
    /// predictions.
    pub output: PredictionOutput,
    /// Set Kubernetes resource quantities for the prediction workflow. Size them for this
    /// workload and the namespace quota.
    pub resources: ResourceRequirements,
    /// Override resources for scoring only. For exact link prediction with Last sampling,
    /// set nvidia.com/gpu to "1" in both requests and limits to select the workspace’s
    /// CUDA predictor. Keep spec.resources CPU-only for materialization. Omit this override
    /// to use spec.resources for scoring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predictor_resources: Option<ResourceRequirements>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum PredictionPopulation {
    GeneratedMissing,
    AllEligible,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReplicaRange {
    /// Set how many replicas to keep available at low load.
    pub min: i32,
    /// Set the highest replica count allowed at peak load. Size it for cluster capacity.
    pub max: i32,
}

/// Limit the request-local facts an inference client can supply for one table.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RequestContextTable {
    /// Graph table alias permitted by the selected model's input contract.
    #[schemars(pattern(r"^[a-z0-9_-]+$"), length(min = 1, max = 63))]
    pub alias: String,
    /// Maximum rows from this table for one example. Use a smaller limit for sparse events.
    #[schemars(range(min = 1, max = 1024))]
    pub max_rows: u32,
}

/// Allow bounded, request-local additions to the model's graph.
#[derive(Clone, Debug, Deserialize, Eq, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.tables.all(t, self.tables.filter(u, u.alias == t.alias).size() == 1)")]
pub struct RequestContext {
    /// Allow only these model-approved tables. List each alias once.
    #[schemars(length(min = 1, max = 16))]
    pub tables: Vec<RequestContextTable>,
    /// Limit the total UTF-8 bytes of serialized context across all examples in one request.
    #[schemars(range(min = 1, max = 1048576))]
    pub max_bytes: u32,
    /// Permit this many seconds of missing base history after the graph's coverage end.
    /// Omit or set zero to require complete coverage through the observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 2592000))]
    pub max_staleness_seconds: Option<u32>,
    /// For temporal links, exclude candidates referenced by submitted rows on the target
    /// relation before selecting the top K. Omit or set false to allow repeat purchases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_context_candidates: Option<bool>,
}

/// Choose the model and graph data to serve. Size the deployment for the expected inference
/// traffic.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "InferenceEndpoint",
    doc = "Configures an inference deployment for a model and graph snapshot, including replicas and request limits.",
    plural = "inferenceendpoints",
    namespaced,
    status = "InferenceEndpointStatus",
    printcolumn(
        name = "Ready",
        type_ = "string",
        json_path = ".status.conditions[?(@.type=='Ready')].status"
    ),
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.deploymentMode == 'Standard' && self.replicas.min >= 0 && self.replicas.max >= self.replicas.min && self.timeoutSeconds > 0 && self.maxBatchSize > 0"
)]
pub struct InferenceEndpointSpec {
    /// Allow request-local facts for a temporal model other than a forecast. Link models
    /// require HistoricalOnly. Omit to serve only observations from the pinned graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_context: Option<RequestContext>,
    /// Selects an approved serving template for online inference replicas. Use it to place
    /// replicas on nodes with the required hardware or availability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Select the model for this workload. Use a producer resource to consume its published
    /// output.
    pub model_source: crate::ModelSource,
    /// Select the graph snapshot for this workload. Use a producer resource to consume its
    /// published output.
    pub graph_snapshot_source: crate::GraphSnapshotSource,
    /// Use Standard, the deployment mode supported by this schema.
    pub deployment_mode: DeploymentMode,
    /// Set the range within which the endpoint can scale.
    pub replicas: ReplicaRange,
    /// Set Kubernetes resource quantities for each serving replica. Size them for this workload
    /// and the namespace quota.
    pub resources: ResourceRequirements,
    /// Set the request timeout in seconds. Size it for expected inference latency.
    pub timeout_seconds: i32,
    /// Limit examples per request. Reduce the limit if large requests exceed the serving pod’s
    /// memory budget.
    pub max_batch_size: i32,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum InferenceEndpointPhase {
    Pending,
    Validating,
    Reconciling,
    Updating,
    Ready,
    Blocked,
    Degraded,
    Failed,
    Deleting,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResolvedInferenceEndpoint {
    pub policy_ref: PolicyReference,
    pub model_ref: PinnedResourceReference,
    pub graph_snapshot_ref: PinnedResourceReference,
    pub serving_runtime_name: String,
    pub serving_runtime_digest: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InferenceEndpointStatus {
    /// Digest of the targeted serving revision. Compare it with the desired and available
    /// revisions during reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_revision_digest: Option<String>,
    /// Resource identities and publications selected from the configured sources. Inspect them
    /// to trace the exact inputs.
    #[serde(default)]
    pub source_bindings: crate::SourceBindings,
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Current stage reported by the controller. Use the conditions or failure details to
    /// diagnose why progress stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<InferenceEndpointPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Serving configuration and inputs resolved by the controller. Inspect them when the
    /// endpoint selects an unexpected model or graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedInferenceEndpoint>,
    /// Reference to the serving resource managed for this endpoint. Inspect that object when a
    /// revision fails to become available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_service_ref: Option<ChildReference>,
    /// Revision the controller intends to serve. Compare it to the available revision during a
    /// rollout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_revision_digest: Option<String>,
    /// Revision available to serve requests. Compare it with the desired revision to follow a
    /// rollout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_revision_digest: Option<String>,
    /// Model digest reported as loaded by the serving revision. Compare it with the expected
    /// model for the rollout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_model_digest: Option<String>,
    /// Graph digest reported as loaded by the serving revision. Compare it with the expected
    /// graph for the rollout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_graph_digest: Option<String>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// Superseded startup failures retained as bounded history after recovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_history: Vec<Failure>,
}
