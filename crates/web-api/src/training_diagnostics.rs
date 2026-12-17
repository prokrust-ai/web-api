//! Training history is discovered from caller-authorized resource identities.
//! Mutable heads publish immutable, verified indexes and observation chunks.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{LazyLock, Mutex},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use prokrust_contracts::{
    MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES, MAX_TRAINING_DIAGNOSTIC_DEFINITION_BYTES,
    MAX_TRAINING_DIAGNOSTIC_HEAD_BYTES, MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
    MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES, TRAINING_DIAGNOSTICS_API_VERSION,
    TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE, TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE,
    TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE, TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE,
    TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE, TrainingCheckpointSelection,
    TrainingDiagnosticEvent as Observation, TrainingDiagnosticMetricValue,
    TrainingDiagnosticPosition, TrainingDiagnosticRecord, TrainingDiagnosticsChunk,
    TrainingDiagnosticsCompleteness, TrainingDiagnosticsDefinition, TrainingDiagnosticsHead,
    TrainingDiagnosticsIdentity, TrainingDiagnosticsIndex, TrainingDiagnosticsIndexPage,
    TrainingDiagnosticsManifest, TrainingDiagnosticsProgress, TrainingDiagnosticsRangeReference,
    TrainingDiagnosticsReference, TrainingDiagnosticsSealedBy, TrainingMetricPhase,
    TrainingMetricPoint as IndexedPoint, TrainingMetricSummary,
    validate_training_diagnostic_records,
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::Sha256;

use super::*;

const MAX_ATTEMPTS: usize = 96;
const MAX_SERIES: usize = 8;
const MAX_POINTS: u32 = 2_000;
const MAX_EVENTS: u32 = 200;
const MAX_OBJECT_READS: usize = 48;
const MAX_READ_BYTES: usize = 16 * 1024 * 1024;
const EXPORT_PAGE_BYTES: usize = 512 * 1024;
const MAX_EXPORT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EXPORT_PAGES: u32 = 128;
const CACHE_BYTES: usize = 16 * 1024 * 1024;
const UNSUPPORTED: &str = "Training diagnostics version is unsupported";

type HistoryResult<T> = Result<T, ConnectError>;

fn bad_request(message: &str) -> ConnectError {
    err(ErrorCode::InvalidArgument, message)
}

fn read_budget() -> ConnectError {
    err(
        ErrorCode::ResourceExhausted,
        "Training history read exceeds its bounded object budget",
    )
}

fn no_history() -> ConnectError {
    err(
        ErrorCode::FailedPrecondition,
        "No committed training diagnostics for this attempt",
    )
}

fn version(value: &Value) -> HistoryResult<()> {
    match value.get("apiVersion").and_then(Value::as_str) {
        Some(TRAINING_DIAGNOSTICS_API_VERSION) => Ok(()),
        Some(_) => Err(err(ErrorCode::Unimplemented, UNSUPPORTED)),
        None => Err(corrupt()),
    }
}

fn json_artifact<T: DeserializeOwned + Validate>(bytes: &[u8]) -> HistoryResult<T> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| corrupt())?;
    version(&value)?;
    if canonical_json_from_slice(bytes).map_err(|_| corrupt())? != bytes {
        return Err(corrupt());
    }
    validated(value)
}

fn epoch(value: Option<u64>) -> HistoryResult<Option<u32>> {
    value
        .map(|value| u32::try_from(value).map_err(|_| err(ErrorCode::Unimplemented, UNSUPPORTED)))
        .transpose()
}

fn terminal(phase: &str) -> bool {
    matches!(phase, "Succeeded" | "Failed" | "Cancelled")
}

#[derive(Clone, Debug)]
struct Attempt {
    uid: String,
    workflow: String,
    retry: u32,
    phase: String,
    manifest: Option<ArtifactReference>,
}

impl Attempt {
    fn prefix(&self, root: &str) -> String {
        format!(
            "{root}{}/train/{}-{}/diagnostics/v1/",
            self.workflow, self.retry, self.uid
        )
    }

    fn from_predecessor(
        root: &str,
        workflow: &str,
        reference: &ArtifactReference,
    ) -> HistoryResult<Self> {
        let expected_prefix = format!("{root}{workflow}/train/");
        let retry_pod = reference
            .uri
            .strip_prefix(&expected_prefix)
            .and_then(|path| path.strip_suffix("/train.json"))
            .ok_or_else(corrupt)?;
        let (retry, pod) = retry_pod.split_once('-').ok_or_else(corrupt)?;
        let retry_number = retry.parse::<u32>().map_err(|_| corrupt())?;
        if !safe_artifact_segment(pod)
            || retry_number > 2
            || retry != retry_number.to_string()
            || reference.media_type != "application/vnd.prokrust.training-pipeline.v1+json"
        {
            return Err(corrupt());
        }
        Ok(Self {
            uid: pod.into(),
            workflow: workflow.into(),
            retry: retry_number,
            phase: "Succeeded".into(),
            manifest: None,
        })
    }

    fn from_reference(root: &str, reference: TrainingDiagnosticsReference) -> HistoryResult<Self> {
        reference.validate().map_err(|_| corrupt())?;
        let relative = reference
            .manifest
            .uri
            .strip_prefix(root)
            .ok_or_else(corrupt)?;
        let parts: Vec<_> = relative.split('/').collect();
        let [
            workflow,
            "train",
            retry_pod,
            "diagnostics",
            "v1",
            "terminal",
            filename,
        ] = parts.as_slice()
        else {
            return Err(corrupt());
        };
        let (retry, pod) = retry_pod.split_once('-').ok_or_else(corrupt)?;
        let retry_number = retry.parse::<u32>().map_err(|_| corrupt())?;
        if !safe_artifact_segment(workflow)
            || !safe_artifact_segment(pod)
            || retry_number > 2
            || retry != retry_number.to_string()
            || pod != reference.attempt_uid
            || !hash_filename(&reference.manifest, filename)
        {
            return Err(corrupt());
        }
        Ok(Self {
            uid: reference.attempt_uid,
            workflow: (*workflow).into(),
            retry: retry_number,
            phase: "Succeeded".into(),
            manifest: Some(reference.manifest),
        })
    }
}

fn hash_filename(reference: &ArtifactReference, filename: &str) -> bool {
    reference
        .digest
        .strip_prefix("sha256:")
        .is_some_and(|hash| filename.strip_suffix(".json") == Some(hash))
}

struct Authority {
    resource_uid: String,
    namespace: String,
    run_uid: String,
    phase: String,
    input_digest: String,
    report_digest: String,
    report_attempt_uid: Option<String>,
    model_selected_epoch: Option<u32>,
    model_selected_step: Option<u64>,
    model_digest: String,
    attempts: Vec<Attempt>,
    selected: Option<usize>,
    attempt_root: String,
    reader: Option<Reader>,
    epoch_limit: Option<u32>,
}

impl Authority {
    fn selected(&self) -> Option<&Attempt> {
        self.selected.and_then(|index| self.attempts.get(index))
    }

    fn context(&self) -> HistoryResult<AttemptRead<'_>> {
        let attempt = self.selected().ok_or_else(no_history)?;
        Ok(AttemptRead {
            reader: self.reader.as_ref().ok_or_else(corrupt)?,
            prefix: attempt.prefix(&self.attempt_root),
            identity: TrainingDiagnosticsIdentity {
                namespace: self.namespace.clone(),
                run_uid: self.run_uid.clone(),
                workflow_uid: attempt.workflow.clone(),
                attempt_uid: attempt.uid.clone(),
                input_digest: self.input_digest.clone(),
            },
            budget: Budget::default(),
        })
    }

    async fn authorize(
        state: &Kubernetes,
        client: Client,
        scope: &TrainingDiagnosticScope,
    ) -> HistoryResult<Self> {
        let kind = match scope.resource_kind.as_str() {
            "TrainingRun" => Kind::TrainingRun,
            "Model" => Kind::Model,
            _ => return Err(bad_request("resourceKind must be TrainingRun or Model")),
        };
        validate_identity(&scope.namespace, &scope.name)?;
        if !safe_artifact_segment(&scope.uid)
            || (!scope.attempt_uid.is_empty() && !safe_artifact_segment(&scope.attempt_uid))
        {
            return Err(bad_request("Exact resource and attempt UIDs are required"));
        }
        let resource = api(client.clone(), &scope.namespace, kind)
            .get(&scope.name)
            .await
            .map_err(kube_error)?;
        check_uid(&resource, &scope.uid)?;
        if resource.metadata.namespace.as_deref() != Some(&scope.namespace)
            || resource.metadata.name.as_deref() != Some(&scope.name)
            || resource.metadata.deletion_timestamp.is_some()
        {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "Resource identity is unavailable",
            ));
        }
        let mut authority = Self {
            resource_uid: scope.uid.clone(),
            namespace: scope.namespace.clone(),
            run_uid: scope.uid.clone(),
            phase: String::new(),
            input_digest: String::new(),
            report_digest: String::new(),
            report_attempt_uid: None,
            model_selected_epoch: None,
            model_selected_step: None,
            model_digest: String::new(),
            attempts: Vec::new(),
            selected: None,
            attempt_root: String::new(),
            reader: None,
            epoch_limit: None,
        };
        match kind {
            Kind::TrainingRun => authority.authorize_run(state, client, &resource).await?,
            Kind::Model => authority.authorize_model(state, client, &resource).await?,
            _ => unreachable!(),
        }
        authority.selected = if scope.attempt_uid.is_empty() {
            authority
                .report_attempt_uid
                .as_ref()
                .and_then(|uid| {
                    authority
                        .attempts
                        .iter()
                        .position(|attempt| &attempt.uid == uid)
                })
                .or_else(|| authority.attempts.len().checked_sub(1))
        } else {
            Some(
                authority
                    .attempts
                    .iter()
                    .position(|attempt| attempt.uid == scope.attempt_uid)
                    .ok_or_else(|| {
                        err(
                            ErrorCode::NotFound,
                            "Diagnostic attempt is unavailable on this resource",
                        )
                    })?,
            )
        };
        Ok(authority)
    }

    async fn authorize_run(
        &mut self,
        state: &Kubernetes,
        client: Client,
        run: &DynamicObject,
    ) -> HistoryResult<()> {
        self.phase = run
            .data
            .pointer("/status/phase")
            .and_then(Value::as_str)
            .unwrap_or("Pending")
            .into();
        self.epoch_limit = run
            .data
            .pointer("/spec/model/maxEpochs")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
        self.model_digest = run
            .data
            .pointer("/status/outputs/model/artifactDigest")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into();
        let Some(value) = run.data.pointer("/status/trainingDiagnostics") else {
            return Ok(());
        };
        if run
            .data
            .pointer("/status/observedGeneration")
            .and_then(Value::as_i64)
            != run.metadata.generation
        {
            return Err(err(
                ErrorCode::FailedPrecondition,
                "Training diagnostics belong to another generation",
            ));
        }
        let status: prokrust_api::TrainingDiagnosticsStatus =
            serde_json::from_value(value.clone()).map_err(|_| corrupt())?;
        let input = reference(&run.data, "/status/input")?;
        self.input_digest.clone_from(&input.digest);
        let reader = Reader::authorize(state, client, &self.namespace, None).await?;
        let expected_root =
            reader.workspace_uri(&format!("runs/training/{}/attempts/", self.run_uid));
        if status.store.uid != reader.store_identity.uid
            || status.store.name != reader.store_identity.name
            || u64::try_from(status.store.generation).ok() != Some(reader.store_identity.generation)
            || status.store.semantic_digest != reader.store_identity.semantic_digest.to_string()
            || status.attempt_root != expected_root
            || input.uri
                != reader.workspace_uri(&format!("runs/training/{}/input.json", self.run_uid))
            || status.attempts.len() > MAX_ATTEMPTS
        {
            return Err(corrupt());
        }
        self.attempt_root = expected_root;
        let mut seen = BTreeSet::new();
        let mut previous = None;
        for attempt in status.attempts {
            let ordinal = (attempt.recovery_ordinal, attempt.retry_ordinal);
            if !seen.insert(attempt.uid.clone())
                || previous.is_some_and(|previous| ordinal <= previous)
                || attempt.retry_ordinal > 2
                || !safe_artifact_segment(&attempt.uid)
                || !safe_artifact_segment(&attempt.workflow_uid)
            {
                return Err(corrupt());
            }
            previous = Some(ordinal);
            let mut observed = Attempt {
                uid: attempt.uid,
                workflow: attempt.workflow_uid,
                retry: attempt.retry_ordinal,
                phase: enum_text(attempt.phase)?,
                manifest: None,
            };
            if let Some(value) = attempt.manifest {
                let manifest = validated_api_reference(value)?;
                check_reference(
                    &observed.prefix(&self.attempt_root),
                    "terminal",
                    &manifest,
                    TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
                    MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES,
                )?;
                observed.manifest = Some(manifest);
            }
            self.attempts.push(observed);
        }
        let sealed_value = status
            .sealed
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| corrupt())?;
        if let Some(sealed) = status.sealed {
            let sealed: TrainingDiagnosticsReference =
                serde_json::from_value(serde_json::to_value(sealed).map_err(|_| corrupt())?)
                    .map_err(|_| corrupt())?;
            self.install_sealed_attempt(Attempt::from_reference(&self.attempt_root, sealed)?)?;
        }
        if self.phase == "Succeeded" && !self.model_digest.is_empty() {
            let result = owner_result(&reader, run, "TrainingRun", "trainingRun").await?;
            if text(&result, "/trainingInputDigest")? != self.input_digest
                || text(&result, "/modelArtifact/digest")? != self.model_digest
                || sealed_value.as_ref().is_some_and(|sealed| {
                    result
                        .get("trainingDiagnostics")
                        .is_some_and(|link| link != sealed)
                })
            {
                return Err(corrupt());
            }
            self.report_digest = text(&result, "/trainingResultDigest")?.into();
            let manifest_ref = reference(&result, "/modelArtifact")?;
            let manifest = reader.manifest(&manifest_ref, ManifestKind::Model).await?;
            if manifest.contract.0.get("trainingDiagnostics") != result.get("trainingDiagnostics")
                || text(&manifest.contract.0, "/trainingInputDigest")? != self.input_digest
                || text(&manifest.contract.0, "/trainingResultDigest")? != self.report_digest
            {
                return Err(corrupt());
            }
            self.model_selected_step = selected_step(&manifest.contract.0)?;
            self.model_selected_epoch = epoch(
                manifest
                    .contract
                    .0
                    .get("selectedEpoch")
                    .and_then(Value::as_u64),
            )?;
            if self.report_attempt_uid.is_none() {
                if let Some(link) = result.get("trainingDiagnostics") {
                    let reference = serde_json::from_value(link.clone()).map_err(|_| corrupt())?;
                    self.install_sealed_attempt(Attempt::from_reference(
                        &self.attempt_root,
                        reference,
                    )?)?;
                } else if let Some(attempt) = recover_retained_attempt(
                    &reader,
                    &self.attempt_root,
                    &manifest_ref,
                    &manifest,
                    &reader.json(&input).await?,
                )
                .await?
                {
                    self.install_sealed_attempt(attempt)?;
                }
            }
        }
        self.reader = Some(reader);
        Ok(())
    }

    async fn authorize_model(
        &mut self,
        state: &Kubernetes,
        client: Client,
        model: &DynamicObject,
    ) -> HistoryResult<()> {
        ready(model)?;
        let run = originating_run(client.clone(), model).await?;
        self.run_uid = text(&model.data, "/spec/trainingRunRef/uid")?.into();
        self.phase = "Succeeded".into();
        self.model_digest = text(&model.data, "/spec/artifact/digest")?.into();
        self.report_digest = text(&model.data, "/spec/trainingResultDigest")?.into();
        let status_link = model.data.pointer("/status/trainingDiagnostics");
        if status_link.is_none() && model.data.pointer("/status/trainingQueryRef").is_none() {
            return Ok(());
        }
        let reader = Reader::authorize(state, client, &self.namespace, None).await?;
        let (model_ref, manifest, input) = retained_model(&reader, model).await?;
        self.model_selected_step = selected_step(&manifest.contract.0)?;
        self.model_selected_epoch = epoch(
            manifest
                .contract
                .0
                .get("selectedEpoch")
                .and_then(Value::as_u64),
        )?;
        let manifest_link = manifest.contract.0.get("trainingDiagnostics");
        if manifest_link.is_some_and(|link| status_link.is_some_and(|status| status != link)) {
            return Err(corrupt());
        }
        let link = manifest_link.or(status_link);
        self.input_digest = text(&manifest.contract.0, "/trainingInputDigest")?.into();
        if let Some(run) = run
            && (text(&run.data, "/status/input/digest")? != self.input_digest
                || run
                    .data
                    .pointer("/status/trainingDiagnostics/sealed")
                    .is_some_and(|live_link| Some(live_link) != link))
        {
            return Err(corrupt());
        }
        self.epoch_limit = input
            .pointer("/spec/model/maxEpochs")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
        self.attempt_root =
            reader.workspace_uri(&format!("runs/training/{}/attempts/", self.run_uid));
        if let Some(link) = link {
            let reference = serde_json::from_value(link.clone()).map_err(|_| corrupt())?;
            self.install_sealed_attempt(Attempt::from_reference(&self.attempt_root, reference)?)?;
        } else if let Some(attempt) =
            recover_retained_attempt(&reader, &self.attempt_root, &model_ref, &manifest, &input)
                .await?
        {
            self.install_sealed_attempt(attempt)?;
        }
        self.reader = Some(reader);
        Ok(())
    }

    fn install_sealed_attempt(&mut self, sealed: Attempt) -> HistoryResult<()> {
        self.report_attempt_uid = Some(sealed.uid.clone());
        if let Some(attempt) = self
            .attempts
            .iter_mut()
            .find(|attempt| attempt.uid == sealed.uid)
        {
            if attempt.workflow != sealed.workflow || attempt.retry != sealed.retry {
                return Err(corrupt());
            }
            if sealed.manifest.is_some() || attempt.manifest.is_none() {
                *attempt = sealed;
            }
        } else {
            // Canonical result recovery can run after completed Pods have been collected.
            self.attempts.push(sealed);
        }
        Ok(())
    }
}

/// The immutable packaging stage pins its exact Train predecessor. This
/// recovers a winning partial head when no trainer seal or controller stamp
/// was possible before the TrainingRun was removed.
async fn recover_retained_attempt(
    reader: &Reader,
    attempt_root: &str,
    model_ref: &ArtifactReference,
    manifest: &Manifest,
    input: &Value,
) -> HistoryResult<Option<Attempt>> {
    let report = reference(&manifest.contract.0, "/trainingResult")?;
    let Some(relative) = report.uri.strip_prefix(attempt_root) else {
        return Ok(None);
    };
    let parts: Vec<_> = relative.split('/').collect();
    let [
        workflow,
        "evaluate-and-package",
        pod,
        "bundle",
        "training-result.json",
    ] = parts.as_slice()
    else {
        return Ok(None);
    };
    let Some((retry, uid)) = pod.split_once('-') else {
        return Err(corrupt());
    };
    if !safe_artifact_segment(workflow)
        || !safe_artifact_segment(uid)
        || !matches!(retry, "0" | "1" | "2")
    {
        return Err(corrupt());
    }
    let root = format!("{attempt_root}{workflow}/evaluate-and-package/{pod}/");
    let Some(bytes) = read_at(
        reader,
        &format!("{root}evaluate-and-package.json"),
        METADATA_LIMIT as u64,
    )
    .await?
    else {
        return Ok(None);
    };
    if canonical_json_from_slice(&bytes).map_err(|_| corrupt())? != bytes {
        return Err(corrupt());
    }
    let stage: Value = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
    let staged_model = reference(&stage, "/data/value/modelManifest")?;
    if text(&stage, "/apiVersion")? != prokrust_contracts::RUNTIME_API_VERSION
        || text(&stage, "/kind")? != "TrainingPipelineArtifact"
        || text(&stage, "/stage")? != "evaluate-and-package"
        || text(&stage, "/data/type")? != "Evaluated"
        || stage.pointer("/context/owner") != input.get("owner")
        || text(&stage, "/context/executionDigest")? != text(input, "/executionDigest")?
        || text(&stage, "/context/query/uid")? != text(input, "/query/uid")?
        || stage.pointer("/context/spec") != input.get("spec")
        || staged_model.uri != format!("{root}bundle/manifest.json")
        || staged_model.digest != model_ref.digest
        || staged_model.size_bytes != model_ref.size_bytes
    {
        return Err(corrupt());
    }
    let predecessor = reference(&stage, "/predecessor")?;
    let attempt = Attempt::from_predecessor(attempt_root, workflow, &predecessor)?;
    let train = reader.json(&predecessor).await?;
    if text(&train, "/apiVersion")? != prokrust_contracts::RUNTIME_API_VERSION
        || text(&train, "/kind")? != "TrainingPipelineArtifact"
        || text(&train, "/stage")? != "train"
        || text(&train, "/data/type")? != "Trained"
        || train.pointer("/context/owner") != input.get("owner")
        || text(&train, "/context/executionDigest")? != text(input, "/executionDigest")?
        || reference(&train, "/data/value/trainingInput")?
            != reference(&manifest.contract.0, "/trainingInput")?
    {
        return Err(corrupt());
    }
    Ok(Some(attempt))
}

async fn read_at(reader: &Reader, uri: &str, limit: u64) -> HistoryResult<Option<Bytes>> {
    let uri = S3Uri::parse(uri).map_err(|_| corrupt())?;
    reader.root.require_contains(&uri)?;
    let path = Path::parse(uri.key).map_err(|_| corrupt())?;
    let result = match reader.store.get(&path).await {
        Ok(result) => result,
        Err(object_store::Error::NotFound { .. }) => return Ok(None),
        Err(error) => return Err(storage_error(error)),
    };
    if result.meta.size == 0 || result.meta.size > limit {
        return Err(corrupt());
    }
    let size = result.meta.size as usize;
    let mut stream = result.into_stream();
    let mut bytes = Vec::with_capacity(size);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(storage_error)?;
        if bytes.len().saturating_add(chunk.len()) > size {
            return Err(corrupt());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != size {
        return Err(corrupt());
    }
    Ok(Some(bytes.into()))
}

fn validated_api_reference(
    reference: prokrust_api::ArtifactReference,
) -> HistoryResult<ArtifactReference> {
    let reference = ArtifactReference {
        uri: reference.uri,
        digest: reference.digest,
        media_type: reference.media_type,
        size_bytes: u64::try_from(reference.size_bytes).map_err(|_| corrupt())?,
    };
    reference.validate().map_err(|_| corrupt())?;
    Ok(reference)
}

fn enum_text(value: impl Serialize) -> HistoryResult<String> {
    match serde_json::to_value(value).map_err(|_| corrupt())? {
        Value::String(text) => Ok(text),
        _ => Err(corrupt()),
    }
}

fn check_reference(
    prefix: &str,
    directory: &str,
    reference: &ArtifactReference,
    media: &str,
    limit: u64,
) -> HistoryResult<()> {
    reference.validate().map_err(|_| corrupt())?;
    if reference.media_type != media || reference.size_bytes == 0 || reference.size_bytes > limit {
        return Err(corrupt());
    }
    let rest = reference.uri.strip_prefix(prefix).ok_or_else(corrupt)?;
    if directory.is_empty() {
        if rest != "definition.json" {
            return Err(corrupt());
        }
    } else if !rest
        .strip_prefix(directory)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|file| hash_filename(reference, file))
    {
        return Err(corrupt());
    }
    Ok(())
}

#[derive(Default)]
struct Budget {
    reads: usize,
    bytes: usize,
}

impl Budget {
    fn consume(&mut self, size: u64) -> HistoryResult<()> {
        let size = usize::try_from(size).map_err(|_| read_budget())?;
        self.reads += 1;
        self.bytes = self.bytes.saturating_add(size);
        if self.reads > MAX_OBJECT_READS || self.bytes > MAX_READ_BYTES {
            return Err(read_budget());
        }
        Ok(())
    }
}

#[derive(Default)]
struct ImmutableCache {
    items: VecDeque<(String, Bytes)>,
    bytes: usize,
}

static CACHE: LazyLock<Mutex<ImmutableCache>> = LazyLock::new(Mutex::default);
type VerifiedHeadCache = VecDeque<(String, Arc<Revision>)>;

#[cfg(test)]
pub(super) fn restart_test_history(scope: &str) {
    let mut heads = VERIFIED_HEADS.lock().unwrap();
    heads.retain(|(key, _)| !key.contains(scope));
    let mut cache = CACHE.lock().unwrap();
    cache.items.retain(|(key, _)| !key.contains(scope));
    cache.bytes = cache.items.iter().map(|(_, bytes)| bytes.len()).sum();
}

static VERIFIED_HEADS: LazyLock<Mutex<VerifiedHeadCache>> = LazyLock::new(Mutex::default);

struct AttemptRead<'a> {
    reader: &'a Reader,
    prefix: String,
    identity: TrainingDiagnosticsIdentity,
    budget: Budget,
}

impl AttemptRead<'_> {
    fn cache_key(&self, reference: &ArtifactReference) -> String {
        format!(
            "{}/{}/{}/{}/{}",
            self.identity.namespace,
            self.reader.store_identity.uid,
            self.reader.store_identity.semantic_digest,
            reference.uri,
            reference.digest
        )
    }

    async fn immutable(
        &mut self,
        reference: &ArtifactReference,
        directory: &str,
        media: &str,
        max: u64,
    ) -> HistoryResult<Bytes> {
        check_reference(&self.prefix, directory, reference, media, max)?;
        // The caller has reauthorized the exact resource and credential scope.
        self.reader.location(reference)?;
        self.budget.consume(reference.size_bytes)?;
        let key = self.cache_key(reference);
        if directory != "chunks"
            && let Ok(mut cache) = CACHE.lock()
            && let Some(index) = cache.items.iter().position(|(id, _)| *id == key)
            && let Some(item) = cache.items.remove(index)
        {
            let bytes = item.1.clone();
            cache.items.push_back(item);
            if bytes.len() as u64 != reference.size_bytes {
                return Err(corrupt());
            }
            return Ok(bytes);
        }
        let bytes = self.reader.read(reference, max as usize).await?;
        if directory != "chunks"
            && let Ok(mut cache) = CACHE.lock()
            && !cache.items.iter().any(|(id, _)| *id == key)
        {
            while cache.bytes.saturating_add(bytes.len()) > CACHE_BYTES || cache.items.len() >= 256
            {
                let Some((_, dropped)) = cache.items.pop_front() else {
                    break;
                };
                cache.bytes = cache.bytes.saturating_sub(dropped.len());
            }
            cache.bytes += bytes.len();
            cache.items.push_back((key, bytes.clone()));
        }
        Ok(bytes)
    }

    async fn head(&mut self) -> HistoryResult<Option<(TrainingDiagnosticsHead, String)>> {
        self.budget.consume(MAX_TRAINING_DIAGNOSTIC_HEAD_BYTES)?;
        let Some(bytes) = read_at(
            self.reader,
            &format!("{}head.json", self.prefix),
            MAX_TRAINING_DIAGNOSTIC_HEAD_BYTES,
        )
        .await?
        else {
            return Ok(None);
        };
        let head: TrainingDiagnosticsHead = json_artifact(&bytes)?;
        if head.identity != self.identity {
            return Err(corrupt());
        }
        Ok(Some((head, sha256(&bytes))))
    }

    async fn index(
        &mut self,
        reference: Option<&ArtifactReference>,
        last_sequence: u64,
    ) -> HistoryResult<Option<TrainingDiagnosticsIndex>> {
        let Some(reference) = reference else {
            return if last_sequence == 0 {
                Ok(None)
            } else {
                Err(corrupt())
            };
        };
        let bytes = self
            .immutable(
                reference,
                "indexes",
                TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
            )
            .await?;
        let index: TrainingDiagnosticsIndex = json_artifact(&bytes)?;
        if index.identity != self.identity
            || index
                .tail
                .last()
                .or_else(|| index.pages.last())
                .map_or(0, |range| range.last_sequence)
                != last_sequence
        {
            return Err(corrupt());
        }
        for range in &index.pages {
            check_reference(
                &self.prefix,
                "pages",
                &range.artifact,
                TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
            )?;
        }
        for range in &index.tail {
            check_reference(
                &self.prefix,
                "chunks",
                &range.artifact,
                TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES,
            )?;
        }
        Ok(Some(index))
    }

    async fn page(
        &mut self,
        range: &TrainingDiagnosticsRangeReference,
    ) -> HistoryResult<Vec<TrainingDiagnosticsRangeReference>> {
        let bytes = self
            .immutable(
                &range.artifact,
                "pages",
                TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_INDEX_BYTES,
            )
            .await?;
        let page: TrainingDiagnosticsIndexPage = json_artifact(&bytes)?;
        let first = page.chunks.first().ok_or_else(corrupt)?;
        let last = page.chunks.last().ok_or_else(corrupt)?;
        if page.identity != self.identity
            || first.first_sequence != range.first_sequence
            || last.last_sequence != range.last_sequence
            || first.first_elapsed_ms != range.first_elapsed_ms
            || last.last_elapsed_ms != range.last_elapsed_ms
        {
            return Err(corrupt());
        }
        for chunk in &page.chunks {
            check_reference(
                &self.prefix,
                "chunks",
                &chunk.artifact,
                TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES,
            )?;
        }
        Ok(page.chunks)
    }

    async fn chunk(
        &mut self,
        definition: &TrainingDiagnosticsDefinition,
        range: &TrainingDiagnosticsRangeReference,
    ) -> HistoryResult<(TrainingDiagnosticsChunk, Bytes)> {
        let bytes = self
            .immutable(
                &range.artifact,
                "chunks",
                TRAINING_DIAGNOSTICS_CHUNK_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_CHUNK_BYTES,
            )
            .await?;
        let chunk: TrainingDiagnosticsChunk = json_artifact(&bytes)?;
        validate_training_diagnostic_records(definition, &chunk).map_err(|_| corrupt())?;
        let first = chunk.records.first().ok_or_else(corrupt)?;
        let last = chunk.records.last().ok_or_else(corrupt)?;
        if first.sequence != range.first_sequence
            || last.sequence != range.last_sequence
            || first.position.elapsed_ms != range.first_elapsed_ms
            || last.position.elapsed_ms != range.last_elapsed_ms
        {
            return Err(corrupt());
        }
        Ok((chunk, bytes))
    }
}

#[derive(Clone)]
struct Revision {
    revision: u64,
    last_sequence: u64,
    progress: TrainingDiagnosticsProgress,
    completeness: TrainingDiagnosticsCompleteness,
    dropped_records: u64,
    updated_at: String,
    reason: String,
    sealed: bool,
    source: String,
    definition: TrainingDiagnosticsDefinition,
    definition_bytes: Bytes,
    index: Option<TrainingDiagnosticsIndex>,
}

struct Frame {
    value: Arc<Revision>,
    stale: bool,
}

impl AttemptRead<'_> {
    async fn revision(&mut self, attempt: &Attempt) -> HistoryResult<Option<Frame>> {
        let cache_key = format!(
            "{}/{}/{}/{}",
            self.identity.namespace,
            self.reader.store_identity.uid,
            self.reader.store_identity.semantic_digest,
            self.prefix
        );
        let previous = VERIFIED_HEADS.lock().ok().and_then(|cache| {
            cache
                .iter()
                .find(|(key, _)| *key == cache_key)
                .map(|(_, value)| value.clone())
        });
        let result = self.load_revision(attempt, previous.as_ref()).await;
        let mut cache = VERIFIED_HEADS.lock().map_err(|_| corrupt())?;
        reconcile_revision(&mut cache, cache_key, result)
    }

    async fn load_revision(
        &mut self,
        attempt: &Attempt,
        previous: Option<&Arc<Revision>>,
    ) -> HistoryResult<Option<Arc<Revision>>> {
        let head = if let Some(manifest) = &attempt.manifest {
            let location = self.reader.location(manifest)?;
            self.budget.consume(0)?;
            let metadata = self
                .reader
                .store
                .head(&location)
                .await
                .map_err(storage_error)?;
            if metadata.size != manifest.size_bytes {
                return Err(corrupt());
            }
            None
        } else {
            self.head().await?
        };
        let manifest_ref = attempt.manifest.as_ref().or_else(|| {
            head.as_ref()
                .and_then(|(head, _)| head.terminal_manifest.as_ref())
        });
        let source = manifest_ref
            .map(|reference| &reference.digest)
            .or_else(|| head.as_ref().map(|(_, digest)| digest));
        let Some(source) = source else {
            return Ok(None);
        };
        if let Some(before) = previous
            && before.source == *source
        {
            return Ok(Some(before.clone()));
        }
        let (
            revision,
            last_sequence,
            progress,
            completeness,
            dropped_records,
            updated_at,
            reason,
            definition_ref,
            index_reference,
            sealed,
        ) = if let Some(reference) = manifest_ref {
            let bytes = self
                .immutable(
                    reference,
                    "terminal",
                    TRAINING_DIAGNOSTICS_MANIFEST_MEDIA_TYPE,
                    MAX_TRAINING_DIAGNOSTIC_MANIFEST_BYTES,
                )
                .await?;
            let manifest: TrainingDiagnosticsManifest = json_artifact(&bytes)?;
            if manifest.identity != self.identity
                || head.as_ref().is_some_and(|(head, _)| {
                    head.revision != manifest.revision
                        || head.last_sequence != manifest.last_sequence
                        || head.index != manifest.index
                        || head.definition != manifest.definition
                })
            {
                return Err(corrupt());
            }
            (
                manifest.revision,
                manifest.last_sequence,
                manifest.progress,
                manifest.completeness,
                manifest.dropped_records,
                manifest.completed_at,
                manifest.reason,
                manifest.definition,
                manifest.index,
                manifest.sealed_by == TrainingDiagnosticsSealedBy::Trainer,
            )
        } else {
            let (head, _) = head.as_ref().ok_or_else(corrupt)?;
            (
                head.revision,
                head.last_sequence,
                head.progress.clone(),
                head.completeness,
                head.dropped_records,
                head.updated_at.clone(),
                String::new(),
                head.definition.clone(),
                head.index.clone(),
                false,
            )
        };
        let definition_bytes = self
            .immutable(
                &definition_ref,
                "",
                TRAINING_DIAGNOSTICS_DEFINITION_MEDIA_TYPE,
                MAX_TRAINING_DIAGNOSTIC_DEFINITION_BYTES,
            )
            .await?;
        let definition: TrainingDiagnosticsDefinition = json_artifact(&definition_bytes)?;
        if definition.identity != self.identity
            || progress
                .selected_checkpoint
                .as_ref()
                .is_some_and(|selection| selection.metric_key != definition.selection_metric)
        {
            return Err(corrupt());
        }
        let index = self.index(index_reference.as_ref(), last_sequence).await?;
        Ok(Some(Arc::new(Revision {
            revision,
            last_sequence,
            progress,
            completeness,
            dropped_records,
            updated_at,
            reason,
            sealed,
            source: source.clone(),
            definition,
            definition_bytes,
            index,
        })))
    }
}

fn reconcile_revision(
    cache: &mut VerifiedHeadCache,
    key: String,
    result: HistoryResult<Option<Arc<Revision>>>,
) -> HistoryResult<Option<Frame>> {
    // Recheck the last verified value after awaiting the object store. An older
    // in-flight response must never replace a newer revision committed here.
    let current = cache
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| value.clone());
    match result {
        Ok(Some(value)) => {
            if let Some(current) = current
                && (current.revision > value.revision
                    || (current.revision == value.revision && current.source != value.source))
            {
                let stale = current.revision == value.revision;
                return Ok(Some(Frame {
                    value: current,
                    stale,
                }));
            }
            cache.retain(|(candidate, _)| *candidate != key);
            cache.push_back((key, value.clone()));
            while cache.len() > 4 {
                cache.pop_front();
            }
            Ok(Some(Frame {
                value,
                stale: false,
            }))
        }
        Ok(None) => Ok(current.map(|value| Frame { value, stale: true })),
        Err(error)
            if current.is_some()
                && matches!(
                    error.code,
                    ErrorCode::Unavailable | ErrorCode::DataLoss | ErrorCode::DeadlineExceeded
                ) =>
        {
            Ok(current.map(|value| Frame { value, stale: true }))
        }
        Err(error) => Err(error),
    }
}

fn scope(
    message: Option<&TrainingDiagnosticScope>,
    explicit_attempt: bool,
) -> HistoryResult<&TrainingDiagnosticScope> {
    let scope = message.ok_or_else(|| bad_request("Diagnostic resource scope is required"))?;
    if explicit_attempt && scope.attempt_uid.is_empty() {
        return Err(bad_request("Exact diagnostic attempt UID is required"));
    }
    Ok(scope)
}

async fn bounded<T>(future: impl Future<Output = HistoryResult<T>>) -> HistoryResult<T> {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .map_err(|_| {
            err(
                ErrorCode::DeadlineExceeded,
                "Training diagnostics read timed out",
            )
        })?
}

impl Kubernetes {
    pub async fn training_diagnostics_summary(
        &self,
        client: Client,
        req: GetTrainingDiagnosticsSummaryRequest,
    ) -> HistoryResult<TrainingDiagnosticsSummaryResponse> {
        let _permit = self.artifact_permit()?;
        bounded(async {
            let authority =
                Authority::authorize(self, client, scope(req.scope.as_option(), false)?).await?;
            let mut response = TrainingDiagnosticsSummaryResponse {
                resource_uid: authority.resource_uid.clone(),
                training_run_uid: authority.run_uid.clone(),
                phase: authority.phase.clone(),
                epoch_limit: authority.epoch_limit,
                model_manifest_digest: authority.model_digest.clone(),
                final_report_digest: if authority.report_attempt_uid.as_deref()
                    == authority.selected().map(|attempt| attempt.uid.as_str())
                {
                    authority.report_digest.clone()
                } else {
                    String::new()
                },
                attempts: authority
                    .attempts
                    .iter()
                    .map(|attempt| TrainingDiagnosticAttempt {
                        uid: attempt.uid.clone(),
                        phase: attempt.phase.clone(),
                        sealed: attempt.manifest.is_some(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            response.availability = if !terminal(&authority.phase) {
                "Pending"
            } else {
                "NotRecorded"
            }
            .into();
            if let Some(attempt) = authority.selected() {
                response.attempt_uid = attempt.uid.clone();
                let mut read = authority.context()?;
                match read.revision(attempt).await {
                    Ok(Some(frame)) => {
                        if let Err(error) =
                            fill_summary(&mut response, &frame, terminal(&attempt.phase))
                        {
                            if error.code != ErrorCode::Unimplemented {
                                return Err(error);
                            }
                            response.availability = "Unsupported".into();
                        }
                    }
                    Ok(None) if terminal(&attempt.phase) || terminal(&authority.phase) => {
                        response.availability = "NotRecorded".into();
                    }
                    Ok(None) => {}
                    Err(error) if error.code == ErrorCode::Unimplemented => {
                        response.availability = "Unsupported".into()
                    }
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::DataLoss
                                | ErrorCode::Unavailable
                                | ErrorCode::DeadlineExceeded
                        ) =>
                    {
                        response.availability = "Unavailable".into();
                    }
                    Err(error) => return Err(error),
                }
            }
            // A partial head can stop before the checkpoint used by the final
            // Model was observed. Keep its raw events without labelling an
            // earlier best-so-far checkpoint as the published selection.
            let is_published_attempt = authority.phase == "Succeeded"
                && (authority.report_attempt_uid.as_deref() == Some(response.attempt_uid.as_str())
                    || (authority.report_attempt_uid.is_none()
                        && authority
                            .selected()
                            .is_some_and(|attempt| attempt.phase == "Succeeded")));
            if is_published_attempt
                && response.selection.as_option().is_some_and(|selection| {
                    selection.epoch != authority.model_selected_epoch
                        || authority.model_selected_epoch.is_none()
                        || authority
                            .model_selected_step
                            .is_some_and(|step| selection.optimizer_step != Some(step))
                })
            {
                response.selection = Default::default();
            }
            let state = serde_json::to_vec(&(
                &response.resource_uid,
                &response.attempt_uid,
                &response.phase,
                &response.availability,
                response.revision,
                &response.updated_at,
                &response.final_report_digest,
                &response.model_manifest_digest,
                response
                    .attempts
                    .iter()
                    .map(|attempt| (&attempt.uid, &attempt.phase, attempt.sealed))
                    .collect::<Vec<_>>(),
            ))
            .map_err(|_| corrupt())?;
            response.state_token = sha256(&state);
            response.not_modified = req.if_revision == Some(response.revision)
                && !req.if_state_token.is_empty()
                && req.if_state_token == response.state_token;
            if response.not_modified {
                response.descriptors.clear();
                response.provenance.clear();
            }
            Ok(response)
        })
        .await
    }

    pub async fn training_metric_series(
        &self,
        client: Client,
        req: GetTrainingMetricSeriesRequest,
        cursor_key: [u8; 32],
    ) -> HistoryResult<TrainingMetricSeriesResponse> {
        let _permit = self.artifact_permit()?;
        bounded(async {
            let scope = scope(req.scope.as_option(), true)?;
            let query = SeriesQuery::from_request(&req)?;
            let authority = Authority::authorize(self, client, scope).await?;
            let attempt = authority.selected().ok_or_else(no_history)?;
            let mut read = authority.context()?;
            let frame = read.revision(attempt).await?.ok_or_else(no_history)?;
            let revision = frame.value.as_ref();
            let mut response = TrainingMetricSeriesResponse {
                resource_uid: authority.resource_uid.clone(),
                attempt_uid: attempt.uid.clone(),
                revision: revision.revision,
                ..Default::default()
            };
            let fingerprint = fingerprint(scope, "series", &query)?;
            let (mut cursor, resync) =
                Cursor::resolve(&req.cursor, &fingerprint, revision, &cursor_key);
            if resync {
                response.resync = true;
                return Ok(response);
            }
            for key in &query.keys {
                if !revision.definition.metrics.iter().any(|entry| {
                    entry.key == *key && entry.phase != TrainingMetricPhase::FinalEvaluation
                }) {
                    return Err(bad_request("Metric key is not a recorded training series"));
                }
            }
            let data = series_data(&mut read, revision, &query, cursor.sequence).await?;
            response.series = data.series;
            response.gaps = data.gaps;
            response.downsampled = data.downsampled;
            cursor.sequence = revision.last_sequence;
            cursor.revision = revision.revision;
            response.cursor = cursor.encode(&cursor_key)?;
            Ok(response)
        })
        .await
    }

    pub async fn training_diagnostic_events(
        &self,
        client: Client,
        req: GetTrainingDiagnosticEventsRequest,
        cursor_key: [u8; 32],
    ) -> HistoryResult<TrainingDiagnosticEventsResponse> {
        let _permit = self.artifact_permit()?;
        bounded(async {
            let scope = scope(req.scope.as_option(), true)?;
            if req.limit > MAX_EVENTS {
                return Err(bad_request("Event limit exceeds 200"));
            }
            let limit = if req.limit == 0 {
                50
            } else {
                req.limit as usize
            };
            let authority = Authority::authorize(self, client, scope).await?;
            let attempt = authority.selected().ok_or_else(no_history)?;
            let mut read = authority.context()?;
            let frame = read.revision(attempt).await?.ok_or_else(no_history)?;
            let revision = frame.value.as_ref();
            let mut response = TrainingDiagnosticEventsResponse {
                resource_uid: authority.resource_uid.clone(),
                attempt_uid: attempt.uid.clone(),
                revision: revision.revision,
                ..Default::default()
            };
            let fingerprint = fingerprint(scope, "events", &())?;
            let (mut cursor, resync) =
                Cursor::resolve(&req.cursor, &fingerprint, revision, &cursor_key);
            if resync {
                response.resync = true;
                return Ok(response);
            }
            let latest = req.cursor.is_empty();
            let (events, sequence) =
                events_page(&mut read, revision, cursor.sequence, limit, latest).await?;
            response.events = events;
            cursor.sequence = sequence;
            cursor.revision = revision.revision;
            response.has_more = !latest && cursor.sequence < revision.last_sequence;
            response.cursor = cursor.encode(&cursor_key)?;
            Ok(response)
        })
        .await
    }

    pub async fn export_training_diagnostics(
        &self,
        client: Client,
        req: ExportTrainingDiagnosticsRequest,
        cursor_key: [u8; 32],
    ) -> HistoryResult<TrainingDiagnosticsExportResponse> {
        let _permit = self.artifact_permit()?;
        bounded(async {
            let scope = scope(req.scope.as_option(), true)?;
            let authority = Authority::authorize(self, client, scope).await?;
            let attempt = authority.selected().ok_or_else(no_history)?;
            let mut read = authority.context()?;
            let frame = read.revision(attempt).await?.ok_or_else(no_history)?;
            let revision = frame.value.as_ref();
            let fingerprint = fingerprint(scope, "export", &())?;
            let (mut cursor, resync) =
                Cursor::resolve(&req.cursor, &fingerprint, revision, &cursor_key);
            let mut response = TrainingDiagnosticsExportResponse {
                resource_uid: authority.resource_uid.clone(),
                attempt_uid: attempt.uid.clone(),
                revision: revision.revision,
                resync,
                ..Default::default()
            };
            if resync {
                return Ok(response);
            }
            if req.cursor.is_empty() {
                cursor.export = Some(ExportSnapshot::new(revision));
            }
            let snapshot = cursor.export.as_mut().ok_or_else(corrupt)?;
            response.revision = cursor.revision;
            // Current indexes append immutable records. The saved high-water
            // mark fixes the export without allowing cursor-supplied object keys.
            let index = revision.index.as_ref();
            let (text, sequence) =
                export_page(&mut read, revision, index, cursor.sequence, snapshot).await?;
            cursor.sequence = sequence;
            response.jsonl = text;
            response.has_more = sequence < snapshot.last_sequence;
            if response.has_more {
                response.cursor = cursor.encode(&cursor_key)?;
            }
            Ok(response)
        })
        .await
    }
}

fn fill_summary(
    response: &mut TrainingDiagnosticsSummaryResponse,
    frame: &Frame,
    attempt_terminal: bool,
) -> HistoryResult<()> {
    use TrainingDiagnosticsCompleteness::{Complete, Disabled, Partial, Recording, Unavailable};
    let revision = &frame.value;
    response.revision = revision.revision;
    response.stage = enum_text(revision.progress.stage)?;
    response.updated_at = revision.updated_at.clone();
    response.elapsed_ms = Some(revision.progress.position.elapsed_ms);
    response.epoch = epoch(revision.progress.position.epoch)?;
    response.epoch_limit = epoch(revision.progress.epoch_limit)?.or(response.epoch_limit);
    response.optimizer_step = revision.progress.position.optimizer_step;
    response.availability = match revision.completeness {
        Disabled => "Disabled",
        Unavailable => "Unavailable",
        _ if frame.stale => "Partial",
        Complete if revision.sealed => "Sealed",
        Partial => "Partial",
        Recording if attempt_terminal || terminal(&response.phase) => "Partial",
        _ => "Live",
    }
    .into();
    response.incomplete = response.availability == "Partial" || revision.dropped_records > 0;
    response.descriptors = revision
        .definition
        .metrics
        .iter()
        .map(descriptor)
        .collect::<Result<_, _>>()?;
    response.selection = revision
        .progress
        .selected_checkpoint
        .as_ref()
        .map(selection_event)
        .transpose()?
        .into();
    response.stop_reason = revision.reason.clone();
    response.completed_epochs = epoch(revision.progress.completed_epochs)?;
    response.axes.push("elapsed".into());
    let positions = revision
        .index
        .iter()
        .flat_map(|index| index.pages.iter().chain(&index.tail))
        .flat_map(|range| &range.summaries)
        .flat_map(|summary| [&summary.first.position, &summary.last.position]);
    if response.epoch.is_some() || positions.clone().any(|position| position.epoch.is_some()) {
        response.axes.push("epoch".into());
    }
    if response.optimizer_step.is_some()
        || positions
            .clone()
            .any(|position| position.optimizer_step.is_some())
    {
        response.axes.push("step".into());
    }
    response.sampling_interval_ms = revision.definition.sampling_interval_ms;
    response.evaluation_mode = enum_text(revision.definition.evaluation_mode)?;
    response.provenance = revision.definition.provenance.clone().into_iter().collect();
    response
        .provenance
        .insert("backend".into(), revision.definition.backend.clone());
    response.provenance.insert(
        "deviceCount".into(),
        revision.definition.device_count.to_string(),
    );
    response
        .provenance
        .insert("seed".into(), revision.definition.seed.clone());
    if let Some(attempt) = response
        .attempts
        .iter_mut()
        .find(|attempt| attempt.uid == response.attempt_uid)
    {
        attempt.sealed |= revision.sealed;
    }
    Ok(())
}

fn descriptor(
    descriptor: &prokrust_contracts::TrainingMetricDescriptor,
) -> HistoryResult<TrainingMetricDescriptor> {
    Ok(TrainingMetricDescriptor {
        key: descriptor.key.clone(),
        label: descriptor.display_name.clone(),
        unit: descriptor.unit.clone(),
        direction: descriptor
            .direction
            .map(enum_text)
            .transpose()?
            .unwrap_or_default(),
        reduction: descriptor.reduction.clone(),
        split: enum_text(descriptor.split)?,
        semantics: enum_text(descriptor.phase)?,
        count_unit: descriptor.count_unit.clone(),
        parameters: descriptor.parameters.clone().into_iter().collect(),
        ..Default::default()
    })
}

fn selection_event(
    selection: &TrainingCheckpointSelection,
) -> HistoryResult<TrainingDiagnosticEvent> {
    Ok(TrainingDiagnosticEvent {
        kind: "checkpointSelected".into(),
        epoch: epoch(Some(selection.epoch))?,
        elapsed_ms: selection
            .position
            .as_ref()
            .map_or(0, |position| position.elapsed_ms),
        optimizer_step: selection
            .position
            .as_ref()
            .and_then(|position| position.optimizer_step),
        metric_key: selection.metric_key.clone(),
        checkpoint_id: selection.checkpoint_id.clone(),
        value: Some(selection.value),
        ..Default::default()
    })
}

fn event(record: &TrainingDiagnosticRecord) -> HistoryResult<Option<TrainingDiagnosticEvent>> {
    let mut event = TrainingDiagnosticEvent {
        sequence: record.sequence,
        elapsed_ms: record.position.elapsed_ms,
        epoch: epoch(record.position.epoch)?,
        optimizer_step: record.position.optimizer_step,
        recorded_at: record.recorded_at.clone(),
        ..Default::default()
    };
    event.kind = match &record.event {
        Observation::Stage { stage } => {
            event.stage = enum_text(*stage)?;
            "stage"
        }
        Observation::Metric { .. } => return Ok(None),
        Observation::Evaluation {
            evaluation_id,
            checkpoint_id,
            ..
        } => {
            event.evaluation_id.clone_from(evaluation_id);
            event.checkpoint_id.clone_from(checkpoint_id);
            "evaluation"
        }
        Observation::CheckpointSelected { selection } => {
            event.checkpoint_id.clone_from(&selection.checkpoint_id);
            event.metric_key.clone_from(&selection.metric_key);
            event.value = Some(selection.value);
            "checkpointSelected"
        }
        Observation::Gap {
            dropped_records,
            reason,
        } => {
            event.dropped_count = *dropped_records;
            event.reason.clone_from(reason);
            "gap"
        }
        Observation::Terminal { reason, outcome } => {
            event.reason.clone_from(reason);
            event.stage = enum_text(*outcome)?;
            "terminal"
        }
    }
    .into();
    Ok(Some(event))
}

#[derive(Clone, Copy, Serialize)]
enum Axis {
    Epoch,
    Step,
    Elapsed,
}

impl Axis {
    fn coordinate(self, position: &TrainingDiagnosticPosition) -> Option<u64> {
        match self {
            Self::Epoch => position.epoch,
            Self::Step => position.optimizer_step,
            Self::Elapsed => Some(position.elapsed_ms),
        }
    }
}

#[derive(Serialize)]
struct SeriesQuery {
    keys: Vec<String>,
    axis: Axis,
    from: Option<u64>,
    to: Option<u64>,
    limit: usize,
}

impl SeriesQuery {
    fn from_request(req: &GetTrainingMetricSeriesRequest) -> HistoryResult<Self> {
        let axis = match req.axis.as_str() {
            "epoch" => Axis::Epoch,
            "step" => Axis::Step,
            "elapsed" => Axis::Elapsed,
            _ => return Err(bad_request("Axis must be epoch, step or elapsed")),
        };
        let mut keys = req.metric_keys.to_vec();
        keys.sort_unstable();
        keys.dedup();
        if keys.is_empty()
            || req.metric_keys.len() > MAX_SERIES
            || keys.iter().any(|key| key.is_empty() || key.len() > 128)
            || matches!((req.from, req.to), (Some(from), Some(to)) if from > to)
            || (req.max_points != 0 && !(4..=MAX_POINTS).contains(&req.max_points))
        {
            return Err(bad_request(
                "Training history requires 1 to 8 metrics, ordered bounds and 4 to 2000 points",
            ));
        }
        Ok(Self {
            keys,
            axis,
            from: req.from,
            to: req.to,
            limit: if req.max_points == 0 {
                MAX_POINTS
            } else {
                req.max_points
            } as usize,
        })
    }

    fn accepts(&self, position: &TrainingDiagnosticPosition) -> bool {
        self.axis.coordinate(position).is_some_and(|coordinate| {
            self.from.is_none_or(|from| coordinate >= from)
                && self.to.is_none_or(|to| coordinate <= to)
        })
    }

    fn overlaps(&self, summary: &TrainingMetricSummary, after: u64) -> bool {
        if summary.last.sequence <= after || self.keys.binary_search(&summary.metric_key).is_err() {
            return false;
        }
        let first = self.axis.coordinate(&summary.first.position);
        let last = self.axis.coordinate(&summary.last.position);
        !(matches!((first, self.to), (Some(first), Some(to)) if first > to)
            || matches!((last, self.from), (Some(last), Some(from)) if last < from)
            || (first.is_none() && last.is_none()))
    }

    fn gap_overlaps(&self, range: &TrainingDiagnosticsRangeReference, after: u64) -> bool {
        range.has_gaps
            && range.last_sequence > after
            && (!matches!(self.axis, Axis::Elapsed)
                || self.from.is_none_or(|from| from <= range.last_elapsed_ms)
                    && self.to.is_none_or(|to| to >= range.first_elapsed_ms))
    }

    fn covered(&self, summary: &TrainingMetricSummary, after: u64) -> bool {
        summary.first.sequence > after
            && self.accepts(&summary.first.position)
            && self.accepts(&summary.last.position)
    }
}

#[derive(Default)]
struct SeriesData {
    series: Vec<TrainingMetricSeries>,
    gaps: Vec<TrainingDiagnosticEvent>,
    downsampled: bool,
}

#[derive(Default)]
struct SeriesBuilder {
    points: BTreeMap<String, Vec<TrainingMetricPoint>>,
    gaps: BTreeMap<u64, TrainingDiagnosticEvent>,
    unknown_gaps: Vec<(u64, u64)>,
    downsampled: bool,
}

impl SeriesBuilder {
    fn indexed(
        &mut self,
        range: &TrainingDiagnosticsRangeReference,
        query: &SeriesQuery,
        after: u64,
    ) -> HistoryResult<()> {
        for summary in range
            .summaries
            .iter()
            .filter(|summary| query.overlaps(summary, after))
        {
            let mut values = [
                &summary.first,
                &summary.minimum,
                &summary.maximum,
                &summary.last,
            ];
            values.sort_unstable_by_key(|point| point.sequence);
            let target = self.points.entry(summary.metric_key.clone()).or_default();
            let mut previous = None;
            for point in values {
                if point.sequence > after
                    && query.accepts(&point.position)
                    && previous != Some(point.sequence)
                {
                    target.push(indexed_point(point)?);
                    previous = Some(point.sequence);
                }
            }
            self.downsampled |= summary.point_count > 1
                && summary.point_count
                    > values
                        .iter()
                        .map(|point| point.sequence)
                        .collect::<BTreeSet<_>>()
                        .len() as u64;
        }
        if query.gap_overlaps(range, after) {
            let sequence = range.first_sequence.max(after.saturating_add(1));
            self.unknown_gaps.push((sequence, range.last_sequence));
            self.gaps
                .entry(sequence)
                .or_insert_with(|| TrainingDiagnosticEvent {
                    sequence,
                    kind: "gap".into(),
                    elapsed_ms: range.first_elapsed_ms,
                    reason: "Committed index reports a telemetry gap in this interval".into(),
                    ..Default::default()
                });
        }
        Ok(())
    }

    fn records(
        &mut self,
        chunk: TrainingDiagnosticsChunk,
        query: &SeriesQuery,
        after: u64,
    ) -> HistoryResult<()> {
        for record in &chunk.records {
            if record.sequence <= after {
                continue;
            }
            if let Observation::Gap { .. } = &record.event
                && (query.accepts(&record.position)
                    || query.axis.coordinate(&record.position).is_none())
            {
                // A gap without a coordinate may still interrupt a visible line.
                self.gaps
                    .insert(record.sequence, event(record)?.ok_or_else(corrupt)?);
            }
            if !query.accepts(&record.position) {
                continue;
            }
            match &record.event {
                Observation::Metric {
                    metric,
                    window_start,
                } if query.keys.binary_search(&metric.metric_key).is_ok() => {
                    self.points
                        .entry(metric.metric_key.clone())
                        .or_default()
                        .push(metric_point(record, metric, window_start.as_ref(), "", "")?);
                }
                Observation::Evaluation {
                    evaluation_id,
                    checkpoint_id,
                    metrics,
                } => {
                    for metric in metrics
                        .iter()
                        .filter(|metric| query.keys.binary_search(&metric.metric_key).is_ok())
                    {
                        self.points
                            .entry(metric.metric_key.clone())
                            .or_default()
                            .push(metric_point(
                                record,
                                metric,
                                None,
                                checkpoint_id,
                                evaluation_id,
                            )?);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn finish(mut self, query: &SeriesQuery) -> SeriesData {
        let mut series = Vec::with_capacity(query.keys.len());
        for key in &query.keys {
            let mut points = self.points.remove(key).unwrap_or_default();
            points.sort_unstable_by_key(|point| point.sequence);
            points.dedup_by_key(|point| point.sequence);
            self.downsampled |= points.len() > query.limit;
            let points = reduce_points(points, query.limit);
            // Exact gap position inside an index-only window is unknown. Mark
            // every visible segment that could cross it, conservatively.
            let mut range = 0;
            for pair in points.windows(2) {
                while self
                    .unknown_gaps
                    .get(range)
                    .is_some_and(|(_, last)| *last < pair[0].sequence)
                {
                    range += 1;
                }
                if self
                    .unknown_gaps
                    .get(range)
                    .is_some_and(|(first, _)| *first <= pair[1].sequence)
                {
                    let sequence = pair[1].sequence;
                    self.gaps
                        .entry(sequence)
                        .or_insert_with(|| TrainingDiagnosticEvent {
                            sequence,
                            kind: "gap".into(),
                            elapsed_ms: pair[1].elapsed_ms,
                            reason: "Committed index reports a telemetry gap in this interval"
                                .into(),
                            ..Default::default()
                        });
                }
            }
            series.push(TrainingMetricSeries {
                key: key.clone(),
                points,
                ..Default::default()
            });
        }
        SeriesData {
            series,
            gaps: self.gaps.into_values().collect(),
            downsampled: self.downsampled,
        }
    }
}

fn indexed_point(point: &IndexedPoint) -> HistoryResult<TrainingMetricPoint> {
    Ok(TrainingMetricPoint {
        sequence: point.sequence,
        epoch: epoch(point.position.epoch)?,
        optimizer_step: point.position.optimizer_step,
        elapsed_ms: point.position.elapsed_ms,
        value: Some(point.value),
        count: point.count,
        weight_sum: point.weight_sum,
        ..Default::default()
    })
}

fn metric_point(
    record: &TrainingDiagnosticRecord,
    metric: &TrainingDiagnosticMetricValue,
    window: Option<&TrainingDiagnosticPosition>,
    checkpoint: &str,
    evaluation: &str,
) -> HistoryResult<TrainingMetricPoint> {
    Ok(TrainingMetricPoint {
        sequence: record.sequence,
        epoch: epoch(record.position.epoch)?,
        optimizer_step: record.position.optimizer_step,
        elapsed_ms: record.position.elapsed_ms,
        value: Some(metric.value),
        count: metric.count,
        weight_sum: metric.weight_sum,
        window_start_elapsed_ms: window.map(|position| position.elapsed_ms),
        window_start_optimizer_step: window.and_then(|position| position.optimizer_step),
        checkpoint_id: checkpoint.into(),
        evaluation_id: evaluation.into(),
        ..Default::default()
    })
}

fn reduce_points(mut points: Vec<TrainingMetricPoint>, limit: usize) -> Vec<TrainingMetricPoint> {
    if points.len() <= limit {
        return points;
    }
    let buckets = limit / 4;
    let width = points.len().div_ceil(buckets);
    let keep: BTreeSet<_> = points
        .chunks(width)
        .flat_map(|bucket| {
            let value = |point: &&TrainingMetricPoint| point.value.unwrap_or_default();
            let min = bucket
                .iter()
                .min_by(|a, b| value(a).total_cmp(&value(b)))
                .map(|point| point.sequence);
            let max = bucket
                .iter()
                .max_by(|a, b| value(a).total_cmp(&value(b)))
                .map(|point| point.sequence);
            [
                bucket.first().map(|point| point.sequence),
                min,
                max,
                bucket.last().map(|point| point.sequence),
            ]
            .into_iter()
            .flatten()
        })
        .collect();
    points.retain(|point| keep.contains(&point.sequence));
    points
}

async fn series_data(
    read: &mut AttemptRead<'_>,
    revision: &Revision,
    query: &SeriesQuery,
    after: u64,
) -> HistoryResult<SeriesData> {
    let Some(index) = &revision.index else {
        return Ok(SeriesData::default());
    };
    let mut builder = SeriesBuilder::default();
    // Broad overview uses summarized pages without fetching raw chunks. A zoom
    // crossing an index boundary resolves only the overlapping child objects.
    for range in &index.pages {
        if range.last_sequence <= after {
            continue;
        }
        let needs_page = range
            .summaries
            .iter()
            .any(|summary| query.overlaps(summary, after) && !query.covered(summary, after));
        if needs_page {
            let chunks = read.page(range).await?;
            for chunk in &chunks {
                add_series_chunk(read, revision, query, after, chunk, &mut builder).await?;
            }
        } else {
            builder.indexed(range, query, after)?;
        }
    }
    for chunk in &index.tail {
        add_series_chunk(read, revision, query, after, chunk, &mut builder).await?;
    }
    let data = builder.finish(query);
    if data.gaps.len() > MAX_POINTS as usize {
        return Err(err(
            ErrorCode::ResourceExhausted,
            "Too many telemetry gaps in this range; select a smaller range",
        ));
    }
    Ok(data)
}

async fn add_series_chunk(
    read: &mut AttemptRead<'_>,
    revision: &Revision,
    query: &SeriesQuery,
    after: u64,
    range: &TrainingDiagnosticsRangeReference,
    builder: &mut SeriesBuilder,
) -> HistoryResult<()> {
    if range.last_sequence <= after {
        return Ok(());
    }
    let bounded_range = query.from.is_some() || query.to.is_some();
    let can_refine = read.budget.reads < 12 && read.budget.bytes < 8 * 1024 * 1024;
    let needs_records = range.summaries.iter().any(|summary| {
        query.overlaps(summary, after)
            && (!query.covered(summary, after) || bounded_range && can_refine)
    }) || (bounded_range && can_refine && query.gap_overlaps(range, after));
    if needs_records {
        let (chunk, _) = read.chunk(&revision.definition, range).await?;
        builder.records(chunk, query, after)
    } else {
        builder.indexed(range, query, after)
    }
}

impl Budget {
    fn fits(&self, size: u64) -> bool {
        usize::try_from(size).is_ok_and(|size| {
            self.reads < MAX_OBJECT_READS && self.bytes.saturating_add(size) <= MAX_READ_BYTES
        })
    }
}

async fn chunk_ranges(
    read: &mut AttemptRead<'_>,
    index: Option<&TrainingDiagnosticsIndex>,
    after: u64,
    until: u64,
    newest_first: bool,
) -> HistoryResult<Vec<TrainingDiagnosticsRangeReference>> {
    let Some(index) = index else {
        return Ok(Vec::new());
    };
    const LOOKAHEAD: usize = 16;
    let overlaps = |range: &TrainingDiagnosticsRangeReference| {
        range.last_sequence > after && range.first_sequence <= until
    };
    let mut ranges = Vec::new();
    let mut collect = |entries: &[TrainingDiagnosticsRangeReference], reversed| {
        let remaining = LOOKAHEAD.saturating_sub(ranges.len());
        if reversed {
            ranges.extend(
                entries
                    .iter()
                    .rev()
                    .filter(|entry| overlaps(entry))
                    .take(remaining)
                    .cloned(),
            );
        } else {
            ranges.extend(
                entries
                    .iter()
                    .filter(|entry| overlaps(entry))
                    .take(remaining)
                    .cloned(),
            );
        }
        ranges.len() == LOOKAHEAD
    };
    if newest_first {
        if !collect(&index.tail, true) {
            for page in index.pages.iter().rev().filter(|entry| overlaps(entry)) {
                if !read.budget.fits(page.artifact.size_bytes) {
                    break;
                }
                let chunks = read.page(page).await?;
                if collect(&chunks, true) {
                    break;
                }
            }
        }
    } else {
        let mut exhausted = false;
        for page in index.pages.iter().filter(|entry| overlaps(entry)) {
            if !read.budget.fits(page.artifact.size_bytes) {
                exhausted = true;
                break;
            }
            let chunks = read.page(page).await?;
            if collect(&chunks, false) {
                exhausted = true;
                break;
            }
        }
        if !exhausted {
            collect(&index.tail, false);
        }
    }
    Ok(ranges)
}

async fn events_page(
    read: &mut AttemptRead<'_>,
    revision: &Revision,
    after: u64,
    limit: usize,
    latest: bool,
) -> HistoryResult<(Vec<TrainingDiagnosticEvent>, u64)> {
    let ranges = chunk_ranges(
        read,
        revision.index.as_ref(),
        after,
        revision.last_sequence,
        latest,
    )
    .await?;
    let mut events = Vec::with_capacity(limit);
    let mut processed = after;
    for range in &ranges {
        if !read.budget.fits(range.artifact.size_bytes) {
            break;
        }
        let (chunk, _) = read.chunk(&revision.definition, range).await?;
        if latest {
            for record in chunk.records.iter().rev() {
                if let Some(event) = event(record)? {
                    events.push(event);
                }
                if events.len() >= limit {
                    break;
                }
            }
        } else {
            for record in chunk
                .records
                .iter()
                .filter(|record| record.sequence > after)
            {
                processed = record.sequence;
                if let Some(event) = event(record)? {
                    events.push(event);
                }
                if events.len() >= limit {
                    break;
                }
            }
        }
        if events.len() >= limit {
            break;
        }
    }
    if latest {
        events.reverse();
        processed = revision.last_sequence;
    } else if processed == after && after < revision.last_sequence {
        return Err(read_budget());
    }
    Ok((events, processed))
}

fn fingerprint(
    scope: &TrainingDiagnosticScope,
    purpose: &str,
    query: &impl Serialize,
) -> HistoryResult<String> {
    let bytes = serde_json::to_vec(&(
        purpose,
        &scope.resource_kind,
        &scope.namespace,
        &scope.name,
        &scope.uid,
        &scope.attempt_uid,
        query,
    ))
    .map_err(|_| corrupt())?;
    Ok(sha256(&bytes))
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    fingerprint: String,
    sequence: u64,
    revision: u64,
    expires_at: i64,
    export: Option<ExportSnapshot>,
}

impl Cursor {
    fn resolve(
        encoded: &str,
        fingerprint: &str,
        revision: &Revision,
        key: &[u8; 32],
    ) -> (Self, bool) {
        if let Some(cursor) = Self::decode(encoded, key)
            && cursor.fingerprint == fingerprint
            && cursor.sequence <= revision.last_sequence
            && cursor.revision <= revision.revision
            && cursor.expires_at >= chrono::Utc::now().timestamp()
        {
            return (cursor, false);
        }
        (
            Self {
                fingerprint: fingerprint.into(),
                sequence: 0,
                revision: revision.revision,
                expires_at: chrono::Utc::now().timestamp().saturating_add(15 * 60),
                export: None,
            },
            !encoded.is_empty(),
        )
    }

    fn encode(&self, key: &[u8; 32]) -> HistoryResult<String> {
        let payload = serde_json::to_vec(self).map_err(|_| corrupt())?;
        let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| corrupt())?;
        mac.update(&payload);
        let signature = mac.finalize().into_bytes();
        Ok(format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(payload),
            URL_SAFE_NO_PAD.encode(signature)
        ))
    }

    fn decode(encoded: &str, key: &[u8; 32]) -> Option<Self> {
        if encoded.len() > 1024 {
            return None;
        }
        let (payload, signature) = encoded.split_once('.')?;
        let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
        mac.update(&payload);
        mac.verify_slice(&signature).ok()?;
        serde_json::from_slice(&payload).ok()
    }
}

#[derive(Deserialize, Serialize)]
struct ExportSnapshot {
    last_sequence: u64,
    bytes: u64,
    pages: u32,
}

impl ExportSnapshot {
    fn new(revision: &Revision) -> Self {
        Self {
            last_sequence: revision.last_sequence,
            bytes: 0,
            pages: 0,
        }
    }
}

fn export_limit() -> ConnectError {
    err(
        ErrorCode::ResourceExhausted,
        "Training diagnostics export exceeds 32 MiB or 128 pages",
    )
}

async fn export_page(
    read: &mut AttemptRead<'_>,
    revision: &Revision,
    index: Option<&TrainingDiagnosticsIndex>,
    after: u64,
    snapshot: &mut ExportSnapshot,
) -> HistoryResult<(String, u64)> {
    if snapshot.pages >= MAX_EXPORT_PAGES || snapshot.bytes >= MAX_EXPORT_BYTES {
        return Err(export_limit());
    }
    let mut text = String::with_capacity(EXPORT_PAGE_BYTES);
    if snapshot.pages == 0 {
        text.push_str(std::str::from_utf8(&revision.definition_bytes).map_err(|_| corrupt())?);
        text.push('\n');
    }
    let ranges = chunk_ranges(read, index, after, snapshot.last_sequence, false).await?;
    let mut processed = after;
    'ranges: for range in &ranges {
        if !read.budget.fits(range.artifact.size_bytes) {
            break;
        }
        let (chunk, bytes) = read.chunk(&revision.definition, range).await?;
        // Keep the exact JSON record bytes, including numeric spelling. The
        // typed chunk above verified the same bytes before this projection.
        #[derive(Deserialize)]
        struct RawChunk<'a> {
            #[serde(borrow)]
            records: Vec<&'a serde_json::value::RawValue>,
        }
        let raw: RawChunk<'_> = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
        if raw.records.len() != chunk.records.len() {
            return Err(corrupt());
        }
        for (record, raw) in chunk.records.iter().zip(raw.records) {
            if record.sequence <= after || record.sequence > snapshot.last_sequence {
                continue;
            }
            let line = raw.get();
            if line.len() + 1 > EXPORT_PAGE_BYTES {
                return Err(export_limit());
            }
            if text.len() + line.len() + 1 > EXPORT_PAGE_BYTES {
                break 'ranges;
            }
            text.push_str(line);
            text.push('\n');
            processed = record.sequence;
        }
    }
    if processed == after && after < snapshot.last_sequence && snapshot.pages != 0 {
        return Err(read_budget());
    }
    snapshot.bytes = snapshot.bytes.saturating_add(text.len() as u64);
    snapshot.pages += 1;
    if snapshot.bytes > MAX_EXPORT_BYTES
        || (processed < snapshot.last_sequence
            && (snapshot.bytes >= MAX_EXPORT_BYTES || snapshot.pages >= MAX_EXPORT_PAGES))
    {
        return Err(export_limit());
    }
    Ok((text, processed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use prokrust_contracts::{TrainingDiagnosticStage, TrainingDiagnosticsEvaluationMode};

    fn identity() -> TrainingDiagnosticsIdentity {
        TrainingDiagnosticsIdentity {
            namespace: "tenant".into(),
            run_uid: "run-1".into(),
            workflow_uid: "workflow-1".into(),
            attempt_uid: "pod-1".into(),
            input_digest: sha256(b"frozen-input"),
        }
    }

    fn reader() -> Reader {
        Reader {
            store: Arc::new(InMemory::new()),
            root: StorageRoot::s3("https://example.test", "artifacts", "tenant/").unwrap(),
            store_identity: PinnedResourceIdentity {
                api_version: prokrust_api::PLATFORM_API_VERSION.into(),
                kind: "ArtifactStore".into(),
                name: "default".into(),
                namespace: "tenant".into(),
                uid: "store-1".into(),
                generation: 1,
                semantic_digest: sha256(b"store").parse().unwrap(),
            },
        }
    }

    fn revision(revision: u64, source: &str) -> Arc<Revision> {
        Arc::new(Revision {
            revision,
            source: source.into(),
            last_sequence: revision,
            progress: TrainingDiagnosticsProgress {
                stage: TrainingDiagnosticStage::Training,
                position: TrainingDiagnosticPosition::default(),
                epoch_limit: None,
                completed_epochs: None,
                selected_checkpoint: None,
            },
            completeness: TrainingDiagnosticsCompleteness::Recording,
            dropped_records: 0,
            updated_at: "2026-11-11T00:00:00Z".into(),
            reason: String::new(),
            sealed: false,
            definition: TrainingDiagnosticsDefinition {
                api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
                kind: "TrainingDiagnosticsDefinition".into(),
                identity: identity(),
                created_at: "2026-11-11T00:00:00Z".into(),
                backend: "Cpu".into(),
                device_count: 1,
                seed: "42".into(),
                evaluation_mode: TrainingDiagnosticsEvaluationMode::ValidationOnly,
                selection_metric: "validation/objective".into(),
                sampling_interval_ms: 5000,
                metrics: vec![],
                provenance: BTreeMap::new(),
            },
            definition_bytes: Bytes::new(),
            index: None,
        })
    }

    #[test]
    fn interleaved_head_reads_cannot_roll_back_a_verified_revision() {
        let mut cache = VecDeque::new();
        let key = "same authorized attempt".to_owned();
        let earlier_in_flight = revision(5, "older");
        let later_in_flight = revision(6, "newer");
        let newest = reconcile_revision(&mut cache, key.clone(), Ok(Some(later_in_flight)))
            .unwrap()
            .unwrap();
        assert_eq!(newest.value.revision, 6);
        let late_older = reconcile_revision(&mut cache, key.clone(), Ok(Some(earlier_in_flight)))
            .unwrap()
            .unwrap();
        assert_eq!(late_older.value.revision, 6);
        let stale = reconcile_revision(&mut cache, key.clone(), Err(corrupt()))
            .unwrap()
            .unwrap();
        assert_eq!(stale.value.revision, 6);
        assert!(stale.stale);
        assert!(
            reconcile_revision(
                &mut cache,
                key,
                Err(err(ErrorCode::PermissionDenied, "denied"))
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn one_hundred_thousand_indexed_points_keep_extrema_with_no_page_or_chunk_reads() {
        let storage = reader();
        let prefix = "s3://artifacts/tenant/attempts/workflow-1/train/0-pod-1/diagnostics/v1/";
        let mut read = AttemptRead {
            reader: &storage,
            prefix: prefix.into(),
            identity: identity(),
            budget: Budget::default(),
        };
        let point = |sequence, value| IndexedPoint {
            sequence,
            value,
            position: TrainingDiagnosticPosition {
                elapsed_ms: sequence * 5,
                epoch: Some(1),
                optimizer_step: Some(sequence),
            },
            count: Some(1),
            weight_sum: None,
        };
        let pages = (0..100)
            .map(|page| {
                let first = page * 1000 + 1;
                let last = first + 999;
                let digest = sha256(page.to_string().as_bytes());
                let uri = format!(
                    "{prefix}pages/{}.json",
                    digest.strip_prefix("sha256:").unwrap()
                );
                TrainingDiagnosticsRangeReference {
                    artifact: ArtifactReference {
                        uri,
                        digest,
                        size_bytes: 1,
                        media_type: TRAINING_DIAGNOSTICS_INDEX_PAGE_MEDIA_TYPE.into(),
                    },
                    first_sequence: first,
                    last_sequence: last,
                    first_elapsed_ms: first * 5,
                    last_elapsed_ms: last * 5,
                    summaries: vec![TrainingMetricSummary {
                        metric_key: "online/objective".into(),
                        point_count: 1000,
                        first: point(first, 0.5),
                        last: point(last, 0.7),
                        minimum: point(first + 1, if page == 19 { -20.0 } else { 0.1 }),
                        maximum: point(first + 2, if page == 91 { 20.0 } else { 0.9 }),
                        has_gaps: false,
                    }],
                    has_gaps: false,
                }
            })
            .collect();
        let mut frame = revision(100_000, "100000-points");
        let frame = Arc::get_mut(&mut frame).unwrap();
        let index = TrainingDiagnosticsIndex {
            api_version: TRAINING_DIAGNOSTICS_API_VERSION.into(),
            kind: "TrainingDiagnosticsIndex".into(),
            identity: identity(),
            pages,
            tail: vec![],
        };
        let bytes =
            prokrust_contracts::canonical_json(&serde_json::to_value(index).unwrap()).unwrap();
        let digest = sha256(&bytes);
        let uri = format!(
            "{prefix}indexes/{}.json",
            digest.strip_prefix("sha256:").unwrap()
        );
        let reference = ArtifactReference {
            uri,
            digest,
            size_bytes: bytes.len() as u64,
            media_type: TRAINING_DIAGNOSTICS_INDEX_MEDIA_TYPE.into(),
        };
        storage
            .store
            .put(
                &storage.location(&reference).unwrap(),
                Bytes::from(bytes).into(),
            )
            .await
            .unwrap();
        frame.index = read.index(Some(&reference), 100_000).await.unwrap();
        let query = SeriesQuery {
            keys: vec!["online/objective".into()],
            axis: Axis::Step,
            from: None,
            to: None,
            limit: 100,
        };
        let result = series_data(&mut read, frame, &query, 0).await.unwrap();
        assert!(result.downsampled);
        let points = &result.series[0].points;
        assert!(points.len() <= 100);
        assert_eq!(points.first().unwrap().sequence, 1);
        assert_eq!(points.last().unwrap().sequence, 100_000);
        assert!(points.iter().any(|point| point.value == Some(-20.0)));
        assert!(points.iter().any(|point| point.value == Some(20.0)));
        assert_eq!(read.budget.reads, 1);
    }

    #[tokio::test]
    #[ignore = "requires a fixture emitted by the trainer publisher test"]
    async fn actual_writer_objects_validate_and_replay_live_and_sealed() {
        let fixture = std::path::PathBuf::from(
            std::env::var_os("PROKRUST_DIAGNOSTICS_WRITER_FIXTURE").unwrap(),
        );
        let storage = reader();
        let attempts = fixture.join("objects/tenant/attempts/workflow-1/train");
        let locator: prokrust_contracts::TrainingDiagnosticsLocator =
            json_artifact(&std::fs::read(attempts.join("diagnostics-attempts/0.json")).unwrap())
                .unwrap();
        let attempt = Attempt {
            uid: locator.identity.attempt_uid.clone(),
            workflow: locator.identity.workflow_uid.clone(),
            retry: locator.retry_ordinal,
            phase: "Running".into(),
            manifest: None,
        };
        let root = storage.workspace_uri("attempts/");
        let prefix = attempt.prefix(&root);
        let prefix_key = S3Uri::parse(&prefix).unwrap().key;
        let attempt_files = attempts
            .join(format!("{}-{}", attempt.retry, attempt.uid))
            .join("diagnostics/v1");
        for directory in ["chunks", "indexes", "pages", "terminal"] {
            let entries = match std::fs::read_dir(attempt_files.join(directory)) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries {
                let entry = entry.unwrap();
                let key = Path::parse(format!(
                    "{prefix_key}{directory}/{}",
                    entry.file_name().to_string_lossy()
                ))
                .unwrap();
                storage
                    .store
                    .put(
                        &key,
                        Bytes::from(std::fs::read(entry.path()).unwrap()).into(),
                    )
                    .await
                    .unwrap();
            }
        }
        for filename in ["definition.json", "head.json"] {
            let key = Path::parse(format!("{prefix_key}{filename}")).unwrap();
            let source = if filename == "head.json" {
                fixture.join("live-head.json")
            } else {
                attempt_files.join(filename)
            };
            storage
                .store
                .put(&key, Bytes::from(std::fs::read(source).unwrap()).into())
                .await
                .unwrap();
        }
        let mut read = AttemptRead {
            reader: &storage,
            prefix: prefix.clone(),
            identity: locator.identity.clone(),
            budget: Budget::default(),
        };
        let live = read.load_revision(&attempt, None).await.unwrap().unwrap();
        assert!(!live.sealed);
        let key = Path::parse(format!("{prefix_key}head.json")).unwrap();
        storage
            .store
            .put(
                &key,
                Bytes::from(std::fs::read(attempt_files.join("head.json")).unwrap()).into(),
            )
            .await
            .unwrap();
        let sealed = read
            .load_revision(&attempt, Some(&live))
            .await
            .unwrap()
            .unwrap();
        assert!(sealed.sealed);
        assert!(sealed.revision > live.revision);
        assert_eq!(sealed.last_sequence, 9);
        let query = SeriesQuery {
            keys: vec!["online/objective".into()],
            axis: Axis::Step,
            from: Some(0),
            to: Some(10),
            limit: 100,
        };
        let series = series_data(&mut read, &sealed, &query, 0).await.unwrap();
        assert_eq!(
            series.series[0]
                .points
                .iter()
                .map(|point| point.value)
                .collect::<Vec<_>>(),
            [Some(0.75), Some(0.15), Some(0.55)]
        );
        assert!(!series.gaps.is_empty());
    }
}
