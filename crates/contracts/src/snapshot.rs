//! Stable snapshot publication binding. Execution history may be collected independently.
use crate::{
    ArtifactReference, ContractError, OwnerKind, PublicationOwner, PublicationPolicy,
    PublicationWorkflow, Validate, validate_sha256_digest, validate_utc_timestamp,
};
use serde::{Deserialize, Serialize};

pub const SNAPSHOT_PUBLICATION_KIND: &str = "SnapshotPublication";
pub const SNAPSHOT_PUBLICATION_MEDIA_TYPE: &str =
    "application/vnd.prokrust.snapshot-publication.v1+json";
const TABLE_RESULT_V1: &str = "application/vnd.prokrust.table-snapshot-result.v1+json";
const TABLE_RESULT_V2: &str = "application/vnd.prokrust.table-snapshot-result.v2+json";
const GRAPH_RESULT_V1: &str = "application/vnd.prokrust.graph-snapshot-result.v1+json";

/// Immutable build input. Resolution may be absent only before the first source freeze.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotBuildInputTarget {
    pub snapshot: PublicationOwner,
    pub data_request_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_resolution: Option<ArtifactReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_inputs: Option<ArtifactReference>,
}
impl Validate for SnapshotBuildInputTarget {
    fn validate(&self) -> Result<(), ContractError> {
        self.snapshot.validate()?;
        if !matches!(
            self.snapshot.kind,
            OwnerKind::TableSnapshot | OwnerKind::GraphSnapshot
        ) {
            return crate::invalid("snapshot.kind", "must be a durable table or graph snapshot");
        }
        validate_sha256_digest(&self.data_request_digest, "snapshot.dataRequestDigest")?;
        if let Some(resolution) = &self.source_resolution {
            resolution.validate()?;
        }
        if let Some(staged) = &self.staged_inputs {
            staged.validate()?;
            if self.source_resolution.is_none() {
                return crate::invalid(
                    "snapshot.stagedInputs",
                    "requires a frozen source resolution",
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPublicationTarget {
    pub snapshot: PublicationOwner,
    pub data_request_digest: String,
    pub data_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_resolution: Option<ArtifactReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_inputs: Option<ArtifactReference>,
}
impl Validate for SnapshotPublicationTarget {
    fn validate(&self) -> Result<(), ContractError> {
        self.snapshot.validate()?;
        if !matches!(
            self.snapshot.kind,
            OwnerKind::TableSnapshot | OwnerKind::GraphSnapshot
        ) {
            return crate::invalid("snapshot.kind", "must be a durable table or graph snapshot");
        }
        validate_sha256_digest(&self.data_request_digest, "snapshot.dataRequestDigest")?;
        validate_sha256_digest(&self.data_identity, "snapshot.dataIdentity")?;
        match self.snapshot.kind {
            OwnerKind::TableSnapshot
                if self
                    .source_resolution
                    .as_ref()
                    .is_none_or(|source| source.digest != self.data_identity) =>
            {
                return crate::invalid(
                    "snapshot.dataIdentity",
                    "table identity must equal its source-resolution digest",
                );
            }
            OwnerKind::GraphSnapshot
                if self.data_identity != self.data_request_digest
                    || self.source_resolution.is_some()
                    || self.staged_inputs.is_some() =>
            {
                return crate::invalid(
                    "snapshot.dataIdentity",
                    "graph identity must equal its exact-input recipe digest",
                );
            }
            _ => {}
        }
        if let Some(staged) = &self.staged_inputs {
            staged.validate()?;
        }
        if let Some(resolution) = &self.source_resolution {
            resolution.validate()?;
        }
        Ok(())
    }
}

/// Written last, create-once, after every result/provenance object is verified.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotPublicationRoot {
    pub api_version: String,
    pub kind: String,
    pub target: SnapshotPublicationTarget,
    pub build: PublicationOwner,
    pub execution_digest: String,
    pub policy: PublicationPolicy,
    pub workflow: PublicationWorkflow,
    pub result: ArtifactReference,
    /// Exact digest of the OwnerResult wrapper, never the data compatibility digest.
    pub artifact_digest: String,
    /// Retained verified PublicationCandidate; must outlive the build CR.
    pub provenance: ArtifactReference,
    pub committed_at: String,
}
impl Validate for SnapshotPublicationRoot {
    fn validate(&self) -> Result<(), ContractError> {
        if self.api_version != crate::ARTIFACTS_API_VERSION
            || self.kind != SNAPSHOT_PUBLICATION_KIND
        {
            return crate::invalid(
                "publication.kind",
                "unsupported snapshot publication contract",
            );
        }
        self.target.validate()?;
        self.build.validate()?;
        if self.build.kind != OwnerKind::SnapshotBuild
            || self.build.namespace != self.target.snapshot.namespace
        {
            return crate::invalid(
                "publication.build",
                "must be a same-namespace SnapshotBuild",
            );
        }
        validate_sha256_digest(&self.execution_digest, "publication.executionDigest")?;
        self.policy.validate()?;
        self.workflow.validate()?;
        self.result.validate()?;
        let supported_result_type = match self.target.snapshot.kind {
            OwnerKind::TableSnapshot => matches!(
                self.result.media_type.as_str(),
                TABLE_RESULT_V1 | TABLE_RESULT_V2
            ),
            OwnerKind::GraphSnapshot => self.result.media_type == GRAPH_RESULT_V1,
            _ => unreachable!("target validation restricts durable snapshot kinds"),
        };
        if !supported_result_type {
            return crate::invalid(
                "publication.result",
                "must be the target snapshot's OwnerResult wrapper",
            );
        }
        self.provenance.validate()?;
        if self.artifact_digest != self.result.digest {
            return crate::invalid(
                "publication.artifactDigest",
                "must equal exact OwnerResult digest",
            );
        }
        validate_utc_timestamp(&self.committed_at, "publication.committedAt")
    }
}

impl SnapshotPublicationRoot {
    /// Validate the durable root/candidate link without consulting a live Build/Workflow.
    pub fn verify_candidate(
        &self,
        candidate: &crate::PublicationCandidate,
    ) -> Result<(), ContractError> {
        self.validate()?;
        candidate.validate()?;
        let (expected_role, expected_manifest) =
            match (&self.target.snapshot.kind, self.result.media_type.as_str()) {
                (OwnerKind::TableSnapshot, TABLE_RESULT_V1) => (
                    crate::ManifestRole::TableSnapshot,
                    crate::TABLE_SNAPSHOT_MEDIA_TYPE,
                ),
                (OwnerKind::TableSnapshot, TABLE_RESULT_V2) => (
                    crate::ManifestRole::TableSnapshot,
                    crate::TABLE_SNAPSHOT_V2_MEDIA_TYPE,
                ),
                (OwnerKind::GraphSnapshot, GRAPH_RESULT_V1) => (
                    crate::ManifestRole::GraphSnapshot,
                    crate::GRAPH_SNAPSHOT_MEDIA_TYPE,
                ),
                _ => unreachable!("root validation restricts kind and result media type"),
            };
        let mut snapshots = candidate.manifests.iter().filter(|manifest| {
            matches!(
                manifest.role,
                crate::ManifestRole::TableSnapshot | crate::ManifestRole::GraphSnapshot
            )
        });
        let matched_snapshot = snapshots.next().is_some_and(|manifest| {
            manifest.role == expected_role && manifest.body.media_type == expected_manifest
        }) && snapshots.next().is_none();
        if candidate.owner != self.build
            || candidate.execution_digest != self.execution_digest
            || candidate.policy != self.policy
            || candidate.workflow != self.workflow
            || candidate.snapshot.as_ref() != Some(&self.target)
            || !matched_snapshot
            || !candidate.manifests.iter().any(|manifest| {
                manifest.role == crate::ManifestRole::OwnerResult
                    && manifest.body.digest == self.result.digest
                    && manifest.body.size_bytes == self.result.size_bytes
                    && manifest.body.media_type == self.result.media_type
                    && manifest.canonical_uri == self.result.uri
            })
        {
            return crate::invalid(
                "publication.provenance",
                "candidate does not bind the committed snapshot/build/result",
            );
        }
        Ok(())
    }
}

pub const STAGED_INPUTS_MEDIA_TYPE: &str = "application/vnd.prokrust.staged-inputs.v1+json";

/// Snapshot-owned complete staging closure, committed only after all copies verify.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StagedInputs {
    pub source_resolution: ArtifactReference,
    pub objects: Vec<StagedInputObject>,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StagedInputObject {
    pub source: crate::SourceObject,
    pub artifact: ArtifactReference,
    pub staged_relative_path: String,
}
impl Validate for StagedInputs {
    fn validate(&self) -> Result<(), ContractError> {
        self.source_resolution.validate()?;
        if self.objects.is_empty() || self.objects.len() > 10_000_000 {
            return crate::invalid("stagedInputs.objects", "invalid complete closure size");
        }
        let mut paths = std::collections::HashSet::new();
        let mut uris = std::collections::HashSet::new();
        for object in &self.objects {
            object.source.validate()?;
            object.artifact.validate()?;
            crate::validate_s3_key(&object.staged_relative_path, "stagedInputs.relativePath")?;
            if !paths.insert(&object.staged_relative_path) || !uris.insert(&object.artifact.uri) {
                return crate::invalid("stagedInputs.objects", "duplicate staged object path");
            }
        }
        Ok(())
    }
}
impl StagedInputs {
    /// Validate metadata binding before independently verifying every referenced object.
    /// The caller must verify canonical bytes/digests and current artifact-store scope.
    pub fn verify_resolution(
        &self,
        reference: &ArtifactReference,
        resolution: &crate::SourceResolution,
    ) -> Result<(), ContractError> {
        self.validate()?;
        resolution.validate()?;
        if &self.source_resolution != reference
            || self.objects.len() != resolution.objects.len()
            || self
                .objects
                .iter()
                .zip(&resolution.objects)
                .any(|(a, b)| &a.source != b)
        {
            return crate::invalid(
                "stagedInputs",
                "closure does not bind the exact source inventory",
            );
        }
        Ok(())
    }
}
