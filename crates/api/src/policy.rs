use std::collections::BTreeMap;

use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::common::{Condition, DigestReference};

fn policy_contract_version() -> String {
    "prokrust.policy/v3".into()
}

fn standard_deployment_mode() -> DeploymentMode {
    DeploymentMode::Standard
}

fn true_value() -> bool {
    true
}

fn hpa_autoscaler() -> AutoscalerClass {
    AutoscalerClass::Hpa
}

fn connection_probe_ttl() -> i32 {
    300
}

fn artifact_store_probe_ttl() -> i32 {
    300
}

fn cancellation_grace() -> i32 {
    30
}

fn workflow_recovery_limit() -> i32 {
    1
}

fn workflow_ttl() -> i32 {
    86_400
}

/// Set the workspace rules for accepting resources, authorizing access, and executing
/// workloads.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "platform.prokrust.ai",
    version = "v1beta1",
    kind = "ProkrustPolicy",
    doc = "Configures Prokrust admission, authorization, and execution policies.",
    plural = "prokrustpolicies",
    namespaced,
    status = "ProkrustPolicyStatus",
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
pub struct ProkrustPolicySpec {
    /// Define which connections, identities, and storage locations workspace workloads may use.
    /// Add a rule when a workload needs a new source or destination.
    pub authorization: PolicyAuthorization,
    /// Limit which workloads the workspace accepts. Choose the bounds that its compute,
    /// storage, and serving capacity can support.
    pub admission: PolicyAdmission,
    /// Select the release, programs, and identities that run approved work. Use settings from
    /// the release installed in this cluster.
    pub execution: PolicyExecution,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyAuthorization {
    /// Select the S3 deployment profile used to check endpoints and TLS. Match the
    /// installation’s AWS, SeaweedFS, or GCP S3-compatible storage deployment.
    pub connection_profile: DeploymentProfile,
    /// List connection permissions by provider and purpose. Add an entry for each connection
    /// the workload must use.
    pub connections: PolicyConnections,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.contractVersion == 'prokrust.policy/v3'")]
pub struct PolicyExecution {
    /// Maps approved, workspace-local template names to Pod scheduling rules and the roles
    /// allowed to use them. Define a template when workloads need a distinct node pool or
    /// scheduling constraint. The installation must authorize the template definition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placement_templates: BTreeMap<String, crate::PlacementTemplate>,
    /// Selects the default template for each workload role. Set a role here to apply
    /// placement when a resource omits its explicit reference. A role without either choice
    /// uses installation placement.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placement_defaults: BTreeMap<crate::PlacementRole, crate::PlacementTemplateRef>,
    /// Names the policy execution contract. This resource accepts prokrust.policy/v3. Use the
    /// value required by the installed CRD.
    #[serde(default = "policy_contract_version")]
    pub contract_version: String,
    /// Identify the release used to run workloads. Update these references together when
    /// switching releases.
    pub release: PolicyRelease,
    /// Bind each workload to a Kubernetes service account. Match the namespace RBAC when
    /// installing or changing workload identities.
    pub identities: PolicyIdentities,
    /// Configure event-triggered table snapshot requests. Omit this section when workloads only
    /// request snapshots directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<PolicyEvents>,
    /// Select the container images for the approved release. Use immutable image digests in
    /// Qualified mode.
    pub images: PolicyImages,
    /// Select the workflow programs supplied by the operator. Use the IDs and versions
    /// supported by the installed release.
    pub programs: PolicyWorkflowPrograms,
    /// Select the KServe runtime and deployment settings used for inference endpoints. Match
    /// the serving installation approved for this workspace.
    pub serving: PolicyServing,
    /// Bind workflows to a Ballista cluster and its protocol, dependency versions, and
    /// capacity. Match the installed cluster when setting these values.
    pub ballista: PolicyBallista,
    /// Set controller timeouts, retention, and conversion capacity. Tune them for the workload
    /// duration and available cluster capacity.
    pub controller: PolicyController,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyRelease {
    /// Use Qualification while testing a release. Use Qualified for workloads that require its
    /// promoted release and immutable images.
    pub mode: ReleaseMode,
    /// Select the release lock that records the approved component versions. Use the lock
    /// published with the release.
    pub lock: DigestReference,
    /// Reference the evidence for a qualified release. Supply the matching promotion artifact
    /// when selecting Qualified mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion: Option<DigestReference>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyAdmission {
    /// Limit graph size and the size of each materialized shard. Choose these limits together
    /// when admitting larger graphs.
    pub graph: GraphAdmission,
    /// Set limits on training data quality and requested model settings. Choose limits that fit
    /// the workspace and the training task.
    pub training: TrainingAdmission,
    /// Limit the number of output partitions a prediction run may request. Choose the range for
    /// the expected output size.
    pub prediction: PredictionAdmission,
    /// Set the request and replica bounds for inference endpoints. Adjust them when the
    /// workspace serving capacity changes.
    pub serving: ServingAdmission,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphAdmission {
    /// Cap the total number of graph nodes. Increase the cap to admit larger node tables after
    /// checking storage and compute capacity.
    pub nodes_max: i64,
    /// Cap the total number of graph edges. Increase the cap for a graph with more
    /// relationships between rows.
    pub edges_max: i64,
    /// Set separate size limits for parts of the graph written to storage. Reduce shard limits
    /// when a worker cannot process one part in memory.
    pub shards: GraphShardingLimits,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingAdmission {
    /// Cap the fraction of training examples with missing labels. Lower it when training must
    /// reject data with incomplete labels.
    pub max_null_label_ratio: f64,
    /// Set the accepted range for each training parameter. These bounds constrain values
    /// requested by training runs.
    pub model: TrainingLimits,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PredictionAdmission {
    /// Set the lowest accepted output partition count. Raise this floor when a large result
    /// needs to be split.
    pub output_partitions_min: i32,
    /// Cap output partitions per prediction run. Lower this cap to limit the number of small
    /// output files.
    pub output_partitions_max: i32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ServingAdmission {
    /// Set the minimum replicas an endpoint may request. Raise the floor when an endpoint must
    /// keep more copies available.
    pub min_replicas: i32,
    /// Cap replicas per endpoint. Lower the cap to limit the workspace capacity one endpoint
    /// can consume.
    pub max_replicas: i32,
    /// Cap the batch size requested by an endpoint. Lower it to limit the work and memory
    /// needed for one batch.
    pub max_batch_size: i32,
    /// Set the longest timeout an endpoint may request. Increase it only for requests expected
    /// to take longer.
    pub max_timeout_seconds: i32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum DeploymentProfile {
    #[serde(rename = "seaweedfs")]
    Seaweedfs,
    #[serde(rename = "aws")]
    Aws,
    #[serde(rename = "gcp-s3-compatible")]
    GcpS3Compatible,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum ReleaseMode {
    Qualification,
    Qualified,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyConnections {
    /// Authorize REST catalog access. An empty list denies catalog access. Add a rule when
    /// tables must be resolved through a catalog.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catalog_rules: Vec<PolicyCatalogConnectionRule>,
    /// Authorize S3 connections. Give each admitted connection its own name, purpose, endpoint,
    /// storage scope, and authentication settings.
    pub rules: Vec<PolicyConnectionRule>,
    /// Authorize native GCS or BigQuery connections. Use a rule for the provider, identity, and
    /// operation the workspace needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gcp_rules: Vec<PolicyGcpConnectionRule>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.serviceAccounts.size() > 0 && self.connectionKind != 'S3Connection'")]
pub struct PolicyGcpConnectionRule {
    /// Use the Kubernetes name of the GCS or BigQuery connection governed by this rule.
    pub connection_name: String,
    /// Select GCSConnection for object storage or BigQueryConnection for dataset access. The
    /// GCP rule rejects S3Connection.
    pub connection_kind: crate::ConnectionKind,
    /// Select Source for reads, Artifact for working storage, or Destination for result export.
    /// Match the connection’s intended operation.
    pub purpose: ConnectionPurpose,
    /// List Kubernetes service accounts allowed to use this connection. Include the workload
    /// account that performs the approved operation.
    pub service_accounts: Vec<String>,
    /// For GCS, name the approved bucket. Use a separate rule to grant access to another
    /// bucket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    /// For GCS, limit permitted object keys to these prefixes. Add an export directory when a
    /// destination needs to write there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_prefixes: Vec<String>,
    /// For BigQuery, name the approved source or destination data project. Choose the project
    /// containing the permitted datasets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// For BigQuery, list the datasets a workload may access. Add a dataset before admitting a
    /// connection that needs it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasets: Vec<String>,
    /// For BigQuery, allow the projects where the workload may run jobs. Use a separate job
    /// project when billing or job permissions are separate from the data project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub job_projects: Vec<String>,
    /// For BigQuery, allow the locations for the configured datasets and jobs. Include another
    /// location only when the data there is in scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<String>,
    /// Allow the names of federation configuration ConfigMaps a workload may use. Include the
    /// approved ConfigMap for external Kubernetes federation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub federation_config_maps: Vec<String>,
    /// Allow the token audiences used by federated workloads. Match the audience configured for
    /// the approved identity provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub federation_audiences: Vec<String>,
    /// For a BigQuery destination, list the permitted write operations. Permit Append to add
    /// rows or Overwrite only when replacement is intended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub big_query_write_modes: Vec<crate::BigQueryWriteMode>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum ConnectionPurpose {
    Source,
    Artifact,
    Destination,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyEndpoint {
    /// Use the approved origin of this endpoint. Update it when the operator moves the
    /// authorized service.
    pub origin: String,
    /// List the IP network ranges where the approved endpoint can resolve. Adjust them when the
    /// service moves to another network.
    pub allowed_resolved_cidrs: Vec<String>,
    /// List IP network ranges that DNS responses must avoid. Use this to exclude a subnet
    /// inside a broader allowed range.
    pub deny_cidrs: Vec<String>,
    /// Keep false to restrict calls to the approved origin. Authorize the new origin if the
    /// service moves.
    pub allow_redirects: bool,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "(self.accessKeyIdKey == 'AWS_ACCESS_KEY_ID' && self.secretAccessKeyKey == 'AWS_SECRET_ACCESS_KEY' && (!has(self.sessionTokenKey) || self.sessionTokenKey == 'AWS_SESSION_TOKEN')) || (self.accessKeyIdKey == 'accessKeyId' && self.secretAccessKeyKey == 'secretAccessKey' && (!has(self.sessionTokenKey) || self.sessionTokenKey == 'sessionToken')) || (self.accessKeyIdKey == 'access-key-id' && self.secretAccessKeyKey == 'secret-access-key' && (!has(self.sessionTokenKey) || self.sessionTokenKey == 'session-token'))"
)]
pub struct SecretReferenceSelection {
    /// Name the workspace Secret containing the approved AWS credentials. Update the rule if
    /// the selected Secret name changes.
    pub name: String,
    /// Name the Secret key that contains the AWS access key ID. Match the key naming convention
    /// used by the selected Secret.
    pub access_key_id_key: String,
    /// Name the Secret key that contains the AWS secret access key. Use the same key naming
    /// convention as the access key ID.
    pub secret_access_key_key: String,
    /// Name the session-token key when the credentials are temporary. Omit it for credentials
    /// without a session token.
    pub session_token_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.secretRefs.size() > 0 || (has(self.workloadIdentityBindings) && self.workloadIdentityBindings.size() > 0)"
)]
pub struct PolicyConnectionAuth {
    /// List Kubernetes service accounts a Secret-authenticated connection may select. Include
    /// the custom account the connection uses to run its workload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_accounts: Vec<String>,
    /// Authorize exact Kubernetes-account, AWS-role, and provider combinations. Use a binding
    /// when the workload obtains AWS credentials through its pod identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workload_identity_bindings: Vec<PolicyWorkloadIdentityBinding>,
    /// List the Secret names and keys approved for AWS credentials. Supply an entry when a
    /// connection uses Secret-based authentication.
    pub secret_refs: Vec<SecretReferenceSelection>,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyWorkloadIdentityBinding {
    /// Restrict the binding to accounts in this namespace. Set it when the same account name
    /// exists in several namespaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 63), pattern(r"^[a-z0-9]([-a-z0-9]*[a-z0-9])?$"))]
    pub namespace: Option<String>,
    /// Use the Kubernetes service account name bound to the approved role. Add a separate
    /// binding for another workload account.
    #[schemars(
        length(min = 1, max = 253),
        pattern(r"^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$")
    )]
    pub service_account: String,
    /// Match the identity mechanism configured on the cluster. Select IRSA for IAM roles for
    /// service accounts or EKSPodIdentity for EKS Pod Identity.
    pub provider: crate::S3WorkloadIdentityProvider,
    /// Use the IAM role ARN the pod may assume. Specify another role for a different permission
    /// set.
    #[schemars(pattern(r"^arn:(aws|aws-us-gov|aws-cn):iam::[0-9]{12}:role/([A-Za-z0-9+=,.@_-]+/)*[A-Za-z0-9+=,.@_-]{1,64}$"), length(max = 2048))]
    pub role_arn: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyConnectionRule {
    /// Use the Kubernetes name of the S3 connection this rule authorizes. Add a separate rule
    /// for a different connection.
    pub connection_name: String,
    /// Identify the permitted use of this S3 connection. Select Source for input data, Artifact
    /// for working storage, or Destination for exported results.
    pub purpose: ConnectionPurpose,
    /// Constrain the storage endpoint before the workload connects. Use values for the approved
    /// deployment.
    pub endpoint: PolicyEndpoint,
    /// Limit the rule to the exact S3 bucket named by the connection. Use a different rule when
    /// the workload needs a different bucket.
    pub bucket: String,
    /// List the object key prefixes admitted inside this bucket. Add a prefix when a workload
    /// needs a new source directory or output location.
    pub allowed_prefixes: Vec<String>,
    /// Match the connection’s bucket addressing mode. Enable path-style addressing when the
    /// approved S3-compatible service requires the bucket in the URL path.
    pub force_path_style: bool,
    /// Authorize the credential or workload identity that may access the bucket. Declare an
    /// allowed Secret selector or workload identity binding.
    pub auth: PolicyConnectionAuth,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyIdentities {
    /// Use the Kubernetes service account assigned to the Prokrust operator controller manager.
    /// Match the account with this workload’s permissions.
    pub controller_manager: String,
    /// Use the Kubernetes service account assigned to the controller that reconciles Ballista
    /// clusters. Match the account with this workload’s permissions.
    pub ballista_cluster_controller: String,
    /// Use the Kubernetes service account assigned to the executor that runs workflow steps.
    /// Match the account with this workload’s permissions.
    pub workflow_executor: String,
    /// Use the Kubernetes service account assigned to the job that checks a connection. Match
    /// the account with this workload’s permissions.
    pub connection_probe: String,
    /// Use the Kubernetes service account assigned to the job that checks artifact storage
    /// access. Match the account with this workload’s permissions.
    pub artifact_store_probe: String,
    /// Use the Kubernetes service account assigned to the job that checks Ballista cluster
    /// health. Match the account with this workload’s permissions.
    pub ballista_health_probe: String,
    /// Use the Kubernetes service account assigned to the workload that stages table inputs.
    /// Match the account with this workload’s permissions.
    pub table_staging: String,
    /// Use the Kubernetes service account assigned to the workload that materializes table
    /// data. Match the account with this workload’s permissions.
    pub table_materializer: String,
    /// Use the Kubernetes service account assigned to the workload that materializes graph
    /// data. Match the account with this workload’s permissions.
    pub graph_materializer: String,
    /// Use the Kubernetes service account assigned to the workload that prepares training data.
    /// Match the account with this workload’s permissions.
    pub training_materializer: String,
    /// Use the Kubernetes service account assigned to the workload that prepares prediction
    /// data. Match the account with this workload’s permissions.
    pub prediction_materializer: String,
    /// Use the Kubernetes service account assigned to the workload that publishes artifacts.
    /// Match the account with this workload’s permissions.
    pub artifact_writer: String,
    /// Use the Kubernetes service account assigned to the training worker that produces a
    /// model. Match the account with this workload’s permissions.
    pub trainer: String,
    /// Use the Kubernetes service account assigned to the worker that computes batch
    /// predictions. Match the account with this workload’s permissions.
    pub batch_predictor: String,
    /// Use the Kubernetes service account assigned to the KServe workload that serves the
    /// model. Match the account with this workload’s permissions.
    pub kserve_runtime: String,
    /// Use the Kubernetes service account assigned to the Argo Events source that consumes
    /// storage notifications. Match the account with this workload’s permissions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argo_event_source: Option<String>,
    /// Use the Kubernetes service account assigned to the Argo Events sensor that submits
    /// requests from matching events. Match the account with this workload’s permissions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argo_sensor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyEvents {
    /// Select the Argo Events EventBus for this workspace. Use the Kubernetes name of the bus
    /// that links the event source and sensor.
    pub event_bus_name: String,
    /// Define which storage notifications may produce which snapshot requests. Add a profile
    /// for an approved source and table.
    pub profiles: Vec<EventProfile>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventProfile {
    /// Give the profile a unique name. Use separate names when different events or target
    /// tables need separate rules.
    pub name: String,
    /// Define how notifications reach the event source. Supply the transport for this event
    /// profile.
    pub transport: EventTransport,
    /// Filter object notifications to the markers that signal a publication is ready. Match the
    /// publisher’s bucket and key convention.
    pub trigger: EventSourceSelector,
    /// Define the table and time coverage for snapshot requests generated by this profile.
    /// Change these together when the target dataset changes.
    pub request: EventRequest,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventTransport {
    /// Select the AWS SQS queue that receives the source notifications. Use the queue for this
    /// source publication.
    pub aws: AwsEventSource,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventRequest {
    /// Select and pin the target table. Use a separate profile when an event must create a
    /// request for a different table.
    pub table: EventTableSelector,
    /// Declare the period for which this publication supplies complete data. Use the period
    /// covered by the source, even if the event arrives later.
    pub coverage: EventCoverage,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AwsEventSource {
    /// Set the AWS Region for the queue. Match the Region in its ARN and URL.
    pub region: String,
    /// Set the SQS URL used to read notifications. Choose the queue receiving the bucket’s
    /// events.
    pub queue_url: String,
    /// Identify the permitted queue by ARN. Use the ARN from the same queue as the queue URL.
    pub queue_arn: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventSourceSelector {
    /// Select the S3 bucket that contains the ready marker. Match the bucket used by the source
    /// publisher.
    pub bucket: String,
    /// Limit matching markers to keys under this prefix. Set it to the publication path for
    /// this table.
    pub ready_key_prefix: String,
    /// Select the suffix used for a ready marker. Use the suffix written after the publisher
    /// finishes the data files.
    pub ready_object_suffix: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventTableSelector {
    /// Name the workspace table that the snapshot request targets. Match the table for this
    /// source publication.
    pub name: String,
    /// Pin the expected table definition by its semantic digest. Update it after approving a
    /// changed table definition.
    pub expected_digest: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EventCoverage {
    /// Set a lower bound when completeness begins at a known timestamp. Omit it if the request
    /// has no lower coverage bound.
    pub complete_from: Option<String>,
    /// Set the timestamp through which the source is complete. Advance it for a publication
    /// covering a later period.
    pub complete_through: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyImages {
    /// Select the release image for the Prokrust operator. Update the image reference when
    /// adopting a compatible build for that workload.
    pub operator: String,
    /// Select the release image for workers that stage and materialize data. Update the image
    /// reference when adopting a compatible build for that workload.
    pub data_job: String,
    /// Select the release image for the CPU training worker. Update the image reference when
    /// adopting a compatible build for that workload.
    pub trainer: String,
    /// Select the release image for the CUDA training worker. Update the image reference when
    /// adopting a compatible build for that workload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trainer_cuda: Option<String>,
    /// Select the CPU batch prediction worker from the installed release.
    pub batch_predictor: String,
    /// Pin the CUDA batch prediction image by digest from the same release. Omit this
    /// reference to disable GPU PredictionRuns in this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_predictor_cuda: Option<String>,
    /// Select the release image for the inference model server. Update the image reference when
    /// adopting a compatible build for that workload.
    pub model_server: String,
    /// Pin the CUDA model server by digest for single-GPU IndependentTemporalV2
    /// endpoints. Omit this setting to disable GPU serving in this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_server_cuda: Option<String>,
    /// Select the release image for the Ballista scheduler. Update the image reference when
    /// adopting a compatible build for that workload.
    pub ballista_scheduler: String,
    /// Select the release image for the Ballista executor pods. Update the image reference when
    /// adopting a compatible build for that workload.
    pub ballista_executor: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExternalObjectReference {
    /// Use the Kubernetes name of the approved ServingRuntime in this namespace. Choose another
    /// name when adopting another approved runtime.
    pub name: String,
    /// Pin the canonical identity and spec digest of the selected ServingRuntime. Update the
    /// digest after approving a runtime spec change.
    pub spec_digest: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum DeploymentMode {
    Standard,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
pub enum AutoscalerClass {
    #[serde(rename = "HPA")]
    Hpa,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyServing {
    /// Select the workspace ServingRuntime that hosts inference. Pin its specification to
    /// detect changes to the deployment.
    pub runtime: ExternalObjectReference,
    /// Select how KServe deploys the endpoint. This release supports Standard mode.
    #[serde(default = "standard_deployment_mode")]
    pub deployment_mode: DeploymentMode,
    /// Keep true. The supported serving deployment exposes inference endpoints within the
    /// cluster.
    #[serde(default = "true_value")]
    pub cluster_local: bool,
    /// Select the endpoint autoscaler. This release supports HPA, the Kubernetes Horizontal Pod
    /// Autoscaler.
    #[serde(default = "hpa_autoscaler")]
    pub autoscaler_class: AutoscalerClass,
    /// Keep true. The supported custom predictor loads model artifacts without the KServe
    /// storage helper.
    #[serde(default = "true_value")]
    pub storage_helper_disabled: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CrateVersions {
    /// Record the installed version of Ballista for distributed plans. Change it with a
    /// compatible engine and client release.
    pub ballista: String,
    /// Record the installed version of DataFusion for query execution. Change it with a
    /// compatible engine and client release.
    pub datafusion: String,
    /// Record the installed version of Arrow for columnar data exchange. Change it with a
    /// compatible engine and client release.
    pub arrow: String,
    /// Record the installed version of Parquet for file encoding and decoding. Change it with a
    /// compatible engine and client release.
    pub parquet: String,
    /// Record the installed version of object_store for storage access. Change it with a
    /// compatible engine and client release.
    pub object_store: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaServiceAccounts {
    /// Use the service account assigned to the Ballista scheduler. Change it with its RBAC and
    /// deployment.
    pub scheduler: String,
    /// Use the service account assigned to Ballista executor pods. Change it when moving
    /// executors to a different approved identity.
    pub executor: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BallistaPorts {
    /// Set the gRPC port used by workflow clients. Match the scheduler endpoint for submitting
    /// distributed work.
    pub workflow_grpc: i32,
    /// Set the REST port used by workflow clients. Match the scheduler endpoint for job status
    /// requests.
    pub workflow_rest: i32,
    /// Set the port used for Arrow Flight on the executor. Match the executor’s configured
    /// Flight endpoint.
    pub executor_flight: i32,
    /// Set the port for exchange of shuffle data. Match the shuffle port configured on the
    /// executors.
    pub executor_shuffle: i32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyBallista {
    /// Select the BallistaCluster resource used for distributed work. Use the name installed
    /// for this workspace.
    pub cluster_name: String,
    /// Select the Ballista release running in this cluster. Change it with the scheduler,
    /// executors, and compatible clients.
    pub release: String,
    /// Pin the upstream Ballista source revision. Copy it from the build used by the selected
    /// release.
    pub upstream_commit: String,
    /// Pin the cluster configuration digest. Update it with the release when adopting a new
    /// cluster configuration.
    pub configuration_digest: String,
    /// Pin the Rust library versions used by the engine and its clients. Use matching builds to
    /// keep plans and data formats compatible.
    pub crate_versions: CrateVersions,
    /// Select separate Kubernetes identities for the scheduler and executors. Match the
    /// accounts assigned to their workloads.
    pub service_accounts: BallistaServiceAccounts,
    /// Record the service ports used by workflows and executors. Use the ports configured on
    /// the installed cluster.
    pub ports: BallistaPorts,
    /// Limit concurrent Ballista producers. Set the value to the concurrency supported by the
    /// cluster and configured for its producer semaphore.
    #[schemars(range(min = 1, max = 16))]
    pub max_concurrent_producers: i32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyController {
    /// Cap concurrent conversion pods across the workspace. Lower the cap to fit workspace
    /// quotas. Omit it to preserve the legacy policy payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 128))]
    pub conversion_parallelism: Option<u32>,
    /// Limit the active duration of a workflow. Choose a deadline that covers the longest
    /// workload the workspace should admit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 60, max = 604800))]
    pub workflow_active_deadline_seconds: Option<u32>,
    /// Limit how long one conversion worker can run. Increase the deadline when a large input
    /// partition legitimately takes longer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 60, max = 172800))]
    pub conversion_worker_deadline_seconds: Option<u32>,
    /// Set how long a successful connection probe remains current. Shorten it to recheck source
    /// access more often.
    #[serde(default = "connection_probe_ttl")]
    pub connection_probe_ttl_seconds: i32,
    /// Set how long a successful artifact store probe remains current. Shorten it when changes
    /// to storage access must be detected sooner.
    #[serde(default = "artifact_store_probe_ttl")]
    pub artifact_store_probe_ttl_seconds: i32,
    /// Set the time in seconds allowed for graceful cancellation. Allow more time when the
    /// workload needs longer to stop.
    #[serde(default = "cancellation_grace")]
    pub cancellation_grace_seconds: i32,
    /// Limit how many times the controller may recover a workflow. Lower the limit when an
    /// interrupted run needs operator review before recovery.
    #[serde(default = "workflow_recovery_limit")]
    pub workflow_recovery_limit: i32,
    /// Set how long finished workflows remain available before cleanup. Increase the retention
    /// period when operators need more time to inspect failures.
    #[serde(default = "workflow_ttl")]
    pub workflow_ttl_after_terminal_seconds: i32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphShardingLimits {
    /// Cap the bytes in one stored graph object. Select a bound compatible with the worker
    /// memory and object storage.
    pub object_bytes_max: i64,
    /// Cap the bytes in an Arrow buffer within a shard. Lower the cap to limit large contiguous
    /// allocations.
    pub arrow_buffer_bytes_max: i64,
    /// Cap node rows per node shard. Lower it to split a large node table into smaller parts.
    pub node_rows_max: i64,
    /// Cap destination nodes per adjacency shard. Lower it to split a large set of edge
    /// destinations across smaller shards.
    pub destination_nodes_max: i64,
    /// Cap edges per adjacency shard. Lower it when a densely connected region produces a large
    /// shard.
    pub edges_max: i64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingLimits {
    /// Set the minimum allowed hidden dimension. Lower the floor to allow a narrower
    /// representation.
    pub hidden_dimension_min: i32,
    /// Set the maximum allowed hidden dimension. Lower the cap to bound model size and memory.
    pub hidden_dimension_max: i32,
    /// Set the minimum allowed number of model layers. Lower the floor to allow shallower
    /// models.
    pub layers_min: i32,
    /// Set the maximum allowed number of model layers. Lower the cap to bound model depth.
    pub layers_max: i32,
    /// Set the minimum allowed neighbor fanout per layer. Lower the floor to allow smaller
    /// neighborhoods.
    pub fanout_per_layer_min: i32,
    /// Set the maximum allowed neighbor fanout per layer. Lower the cap to limit how many
    /// neighbors training samples at each layer.
    pub fanout_per_layer_max: i32,
    /// Set the minimum allowed training batch size. Lower the floor to allow smaller batches.
    pub batch_size_min: i32,
    /// Set the maximum allowed training batch size. Lower the cap when batch memory is limited.
    pub batch_size_max: i32,
    /// Set the minimum allowed requested epoch limit. Lower the floor to allow short test runs.
    pub max_epochs_min: i32,
    /// Set the maximum allowed requested epoch limit. Lower the cap to limit the number of
    /// training passes.
    pub max_epochs_max: i32,
    /// Set the minimum allowed early-stopping patience. Raise the floor to allow more
    /// evaluations before stopping.
    pub early_stopping_patience_min: i32,
    /// Set the maximum allowed early-stopping patience. Lower the cap to limit how long
    /// training waits for improvement.
    pub early_stopping_patience_max: i32,
    /// Set the minimum allowed dropout probability. Raise the floor to require some dropout.
    pub dropout_min: f64,
    /// Set an exclusive upper bound on dropout probability. Lower the ceiling to keep runs from
    /// discarding too many activations.
    pub dropout_max_exclusive: f64,
    /// Set an exclusive lower bound on learning rate. Lower the floor to permit smaller
    /// optimization steps.
    pub learning_rate_min_exclusive: f64,
    /// Set the maximum allowed learning rate. Lower the cap to prevent runs from requesting
    /// larger optimization steps.
    pub learning_rate_max: f64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProkrustPolicyStatus {
    /// Resource generation evaluated by the controller. Compare it with metadata.generation to
    /// check whether the status covers the current spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    /// Digest of the interpreted definition. Check readiness and generation before using it to
    /// pin a dependent resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_digest: Option<String>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Resolved policy configuration. Inspect it to see the settings used by dependent
    /// resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedPolicy>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResolvedPolicy {
    pub release_lock: DigestReference,
    pub release_promotion: Option<DigestReference>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workflow_template_digests: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workflow_program_digests: BTreeMap<String, String>,
    pub serving_runtime_digest: String,
    pub event_profiles: BTreeMap<String, String>,
    pub service_account_uids: BTreeMap<String, String>,
    pub validated_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkflowProgramReference {
    /// Use the program identifier supplied for this workflow by the selected operator release.
    pub program_id: String,
    /// Pin the program version for this workflow. Update it when adopting a release with a
    /// different program version.
    pub version: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyWorkflowPrograms {
    /// Use the operator-owned `prokrust.table-snapshot` program to build workflows for table
    /// snapshots. Select the program version from the installed operator release.
    pub table_snapshot: WorkflowProgramReference,
    /// Use the operator-owned `prokrust.graph-snapshot` program to build workflows for graph
    /// snapshots. Select the program version from the installed operator release.
    pub graph_snapshot: WorkflowProgramReference,
    /// Use the operator-owned `prokrust.training-run` program to build workflows for training
    /// runs. Select the program version from the installed operator release.
    pub training_run: WorkflowProgramReference,
    /// Use the operator-owned `prokrust.prediction-run` program to build workflows for
    /// prediction runs. Select the program version from the installed operator release.
    pub prediction_run: WorkflowProgramReference,
}

/// Explicit catalog allowlist. Empty rules deny catalog access.
#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.connectionName != '' && self.endpoint.origin.startsWith('https://') && !self.endpoint.allowRedirects && self.allowedNamespaces.size() > 0"
)]
pub struct PolicyCatalogConnectionRule {
    /// Name the connection permitted to access this catalog. Use the exact name of the
    /// workspace resource.
    pub connection_name: String,
    /// Constrain the catalog endpoint before the workload connects. Use values for the approved
    /// deployment.
    pub endpoint: PolicyEndpoint,
    /// List the catalog namespaces the connection may access. Restrict the list when a catalog
    /// contains several teams’ tables.
    pub allowed_namespaces: Vec<Vec<String>>,
    /// Limit access to named tables in the permitted namespaces. An empty list permits all
    /// tables in those namespaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tables: Vec<String>,
    /// List Kubernetes service accounts allowed to use this catalog rule. Add the account used
    /// by the approved workload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_accounts: Vec<String>,
    /// List the permitted bearer-token Secret references. Supply a reference for a catalog that
    /// needs token authentication.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bearer_secret_refs: Vec<crate::CatalogSecretReference>,
}
