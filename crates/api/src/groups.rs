//! Kubernetes identities for the shipped core resource registry.
//! Artifact, runtime, release and connector protocol versions are independent.

pub const RESOURCE_VERSION: &str = "v1beta1";
pub const DATA_API_GROUP: &str = "data.prokrust.ai";
pub const ML_API_GROUP: &str = "ml.prokrust.ai";
pub const PLATFORM_API_GROUP: &str = "platform.prokrust.ai";
pub const DATA_API_VERSION: &str = "data.prokrust.ai/v1beta1";
pub const ML_API_VERSION: &str = "ml.prokrust.ai/v1beta1";
pub const PLATFORM_API_VERSION: &str = "platform.prokrust.ai/v1beta1";

/// Unknown kinds and independently registered provider resources are excluded.
pub fn resource_api_group(kind: &str) -> Option<&'static str> {
    match kind {
        "Table"
        | "TableProfile"
        | "TableSnapshot"
        | "Graph"
        | "GraphSnapshot"
        | "SnapshotPreparation"
        | "SnapshotBuild" => Some(DATA_API_GROUP),
        "PredictionQuery" | "TrainingRun" | "TrainingStudy" | "Model" | "PredictionRun"
        | "InferenceEndpoint" => Some(ML_API_GROUP),
        "ArtifactStore"
        | "BallistaCluster"
        | "LicenseActivation"
        | "ProkrustPolicy"
        | "ProkrustAccessBinding"
        | "PerformanceCapture" => Some(PLATFORM_API_GROUP),
        _ => None,
    }
}

pub fn resource_api_version(kind: &str) -> Option<&'static str> {
    match resource_api_group(kind) {
        Some(DATA_API_GROUP) => Some(DATA_API_VERSION),
        Some(ML_API_GROUP) => Some(ML_API_VERSION),
        Some(PLATFORM_API_GROUP) => Some(PLATFORM_API_VERSION),
        _ => None,
    }
}
