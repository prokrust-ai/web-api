//! Caller-authorized validation and discovery of workspace pod placement choices.
use std::collections::BTreeMap;

use connectrpc::{ConnectError, ErrorCode};
use kube::Client;
use prokrust_api::{
    PlacementRole as Role, PlacementTemplate, PlacementTemplateRef, PodPlacement, PolicyExecution,
};
use serde_json::{Value, json};

use crate::WorkloadPlacementProfile;
use crate::kubernetes::{Kind, api, kube_error};

fn invalid(message: impl Into<String>) -> ConnectError {
    ConnectError::new(ErrorCode::InvalidArgument, message.into())
}

#[derive(Default)]
pub(crate) struct Catalog {
    templates: BTreeMap<String, PlacementTemplate>,
    serving_amd64: bool,
}

impl Catalog {
    pub fn from_env() -> Result<Self, String> {
        let raw = std::env::var("PROKRUST_PLACEMENT_TEMPLATES").unwrap_or_else(|_| "{}".into());
        let templates: BTreeMap<String, PlacementTemplate> =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        for (name, template) in &templates {
            template
                .validate()
                .map_err(|e| format!("placementTemplates[{name}]: {e}"))?;
        }
        let serving_amd64 =
            match std::env::var("PROKRUST_SERVING_WORKLOAD_PLACEMENT_PROFILE").as_deref() {
                Ok("amd64") => true,
                Ok("inherit") | Err(std::env::VarError::NotPresent) => false,
                _ => return Err("Unknown serving placement profile".into()),
            };
        Ok(Self {
            templates,
            serving_amd64,
        })
    }

    fn baseline(&self, profile: WorkloadPlacementProfile, role: Role) -> PodPlacement {
        let fields = if role == Role::Serving && self.serving_amd64 {
            json!({"nodeSelector":{"kubernetes.io/arch":"amd64"},"tolerations":[{"key":"nvidia.com/gpu","operator":"Exists","effect":"NoSchedule"}]})
        } else if profile == WorkloadPlacementProfile::Arm64 {
            json!({"nodeSelector":{"kubernetes.io/arch":"arm64"},"tolerations":[{"key":"kubernetes.io/arch","operator":"Equal","value":"arm64","effect":"NoSchedule"}]})
        } else {
            return PodPlacement::default();
        };
        serde_json::from_value(fields).expect("static placement")
    }

    fn default_arch(&self, policy: &PolicyExecution, role: Role) -> Option<&str> {
        let reference = policy.placement_defaults.get(&role)?;
        let template = self.templates.get(&reference.name)?;
        if policy.placement_templates.get(&reference.name) != Some(template) {
            return None;
        }
        template
            .placement
            .node_selector
            .get("kubernetes.io/arch")
            .map(String::as_str)
    }

    fn submission_baseline(
        &self,
        profile: WorkloadPlacementProfile,
        role: Role,
        policy: Option<&PolicyExecution>,
        cuda: bool,
    ) -> PodPlacement {
        if cuda && matches!(role, Role::Trainer | Role::Predictor | Role::Serving) {
            return serde_json::from_value(json!({
                    "nodeSelector": {"kubernetes.io/arch": "amd64"},
                    "tolerations": [{"key": "nvidia.com/gpu", "operator": "Exists", "effect": "NoSchedule"}]
                }))
                .expect("static CUDA placement");
        }
        if role == Role::Trainer
            && let Some(arch) = policy.and_then(|policy| self.default_arch(policy, role))
        {
            return PodPlacement {
                node_selector: BTreeMap::from([("kubernetes.io/arch".into(), arch.into())]),
                ..PodPlacement::default()
            };
        }
        self.baseline(profile, role)
    }

    fn resolve(
        &self,
        policy: &PolicyExecution,
        role: Role,
        reference: &PlacementTemplateRef,
        baseline: &PodPlacement,
    ) -> Result<prokrust_api::ResolvedPlacement, String> {
        let resolved = prokrust_api::resolve_placement(policy, role, Some(reference), baseline)?;
        if self.templates.get(&reference.name) != policy.placement_templates.get(&reference.name) {
            return Err(format!(
                "placement template {} does not match an installation-approved definition",
                reference.name
            ));
        }
        Ok(resolved)
    }

    pub fn validate_policy(
        &self,
        spec: &Value,
        profile: WorkloadPlacementProfile,
    ) -> Result<(), ConnectError> {
        let execution = &spec["execution"];
        if execution.get("placementTemplates").is_none()
            && execution.get("placementDefaults").is_none()
        {
            return Ok(());
        }
        let policy: PolicyExecution = serde_json::from_value(execution.clone())
            .map_err(|e| invalid(format!("spec.execution: {e}")))?;
        prokrust_api::validate_placement_policy(&policy).map_err(invalid)?;
        for (name, template) in &policy.placement_templates {
            if self.templates.get(name) != Some(template) {
                return Err(invalid(format!(
                    "spec.execution.placementTemplates.{name} must match its installation-approved definition"
                )));
            }
        }
        for (role, reference) in &policy.placement_defaults {
            let baseline = self.submission_baseline(profile, *role, Some(&policy), false);
            self.resolve(&policy, *role, reference, &baseline)
                .map_err(|e| invalid(format!("spec.execution.placementDefaults.{role:?}: {e}")))?;
        }
        Ok(())
    }

    pub fn options(
        &self,
        execution: &Value,
        profile: WorkloadPlacementProfile,
    ) -> Result<Option<Value>, ConnectError> {
        let roles = [
            Role::Trainer,
            Role::Materialization,
            Role::Predictor,
            Role::SnapshotTable,
            Role::SnapshotGraph,
            Role::Serving,
            Role::BallistaScheduler,
            Role::BallistaExecutor,
            Role::BallistaProbe,
            Role::ArtifactStoreProbe,
            Role::ConnectorRuntime,
            Role::ConnectorProbe,
        ];
        let policy: Option<PolicyExecution> = if execution.get("placementTemplates").is_some()
            || execution.get("placementDefaults").is_some()
        {
            Some(
                serde_json::from_value(execution.clone())
                    .map_err(|e| invalid(format!("spec.execution: {e}")))?,
            )
        } else {
            None
        };
        let policy = policy.as_ref();
        let mut options = self.options_for(policy, profile, &roles, false);
        let trainer_enabled = image_enabled(execution, "trainerCuda");
        if trainer_enabled {
            options["cudaTrainerAvailable"] = json!(true);
        }
        if policy.is_some() || trainer_enabled {
            options["cudaTrainer"] = self.options_for(policy, profile, &[Role::Trainer], true);
        }
        if image_enabled(execution, "batchPredictorCuda") {
            options["cudaPredictor"] = self.options_for(policy, profile, &[Role::Predictor], true);
        }
        if image_enabled(execution, "modelServerCuda") {
            options["cudaServing"] = self.options_for(policy, profile, &[Role::Serving], true);
        }
        Ok((options != json!({"effective":{}})).then_some(options))
    }

    fn options_for(
        &self,
        policy: Option<&PolicyExecution>,
        profile: WorkloadPlacementProfile,
        roles: &[Role],
        cuda: bool,
    ) -> Value {
        let mut templates = json!({});
        let mut effective = json!({});
        let mut defaults = json!({});
        let mut errors = json!({});
        for &role in roles {
            let role_key = serde_json::to_value(role).expect("role");
            let key = role_key.as_str().expect("role string");
            let baseline = self.submission_baseline(profile, role, policy, cuda);
            if baseline != PodPlacement::default() {
                effective[key][""] = json!(baseline);
            }
            let Some(policy) = policy else { continue };
            for (name, template) in &policy.placement_templates {
                if !template.allowed_roles.contains(&role) {
                    continue;
                }
                let reference = PlacementTemplateRef { name: name.clone() };
                if let Ok(resolved) = self.resolve(policy, role, &reference, &baseline) {
                    effective[key][name] = json!(resolved.placement);
                    if templates.get(name).is_none() {
                        templates[name] = json!(template);
                        templates[name]["allowedRoles"] = json!([]);
                    }
                    templates[name]["allowedRoles"]
                        .as_array_mut()
                        .expect("template roles")
                        .push(role_key.clone());
                }
            }
            if let Some(reference) = policy.placement_defaults.get(&role)
                && !(cuda
                    && self
                        .default_arch(policy, role)
                        .is_some_and(|arch| arch != "amd64"))
            {
                defaults[key] = json!(reference);
                if let Err(message) = self.resolve(policy, role, reference, &baseline) {
                    errors[key] = json!(message);
                }
            }
        }
        if policy.is_none() {
            return json!({"effective":effective});
        }
        json!({"templates":templates,"effective":effective,"defaults":defaults,"errors":errors})
    }

    pub async fn check_refs(
        &self,
        client: Client,
        ns: &str,
        refs: &[(String, Role, &Value)],
        profile: WorkloadPlacementProfile,
        cuda: bool,
    ) -> Result<Vec<Value>, ConnectError> {
        if refs.is_empty() {
            return Ok(vec![]);
        }
        let policy = api(client, ns, Kind::ProkrustPolicy)
            .get("default")
            .await
            .map_err(kube_error)?;
        let policy: PolicyExecution =
            serde_json::from_value(policy.data["spec"]["execution"].clone())
                .map_err(|e| invalid(format!("spec.execution: {e}")))?;
        refs.iter()
            .map(|(path, role, value)| {
                let reference: PlacementTemplateRef = serde_json::from_value((*value).clone())
                    .map_err(|e| invalid(format!("{path}: {e}")))?;
                let baseline = self.submission_baseline(profile, *role, Some(&policy), cuda);
                let result = self
                    .resolve(&policy, *role, &reference, &baseline)
                    .map_err(|e| invalid(format!("{path}: {e}")))?;
                Ok(json!({"field":path,"resolved":result}))
            })
            .collect()
    }
}

fn image_enabled(execution: &Value, name: &str) -> bool {
    execution
        .get("images")
        .and_then(|images| images.get(name))
        .and_then(Value::as_str)
        .is_some_and(|image| !image.trim().is_empty())
}

pub(crate) fn requires_cuda(kind: Kind, spec: &Value) -> bool {
    let template = match kind {
        Kind::TrainingRun | Kind::InferenceEndpoint => spec,
        Kind::TrainingStudy => &spec["template"],
        Kind::PredictionRun => {
            return spec
                .pointer("/predictorResources/limits/nvidia.com~1gpu")
                .is_some();
        }
        _ => return false,
    };
    template
        .pointer("/resources/limits/nvidia.com~1gpu")
        .is_some()
}

pub(crate) fn references(
    kind: Kind,
    spec: &Value,
) -> Result<Vec<(String, Role, &Value)>, ConnectError> {
    let mut refs = Vec::new();
    let mut add = |path: &str, role| {
        if let Some(value) = spec.pointer(path) {
            refs.push((format!("spec{}", path.replace('/', ".")), role, value))
        }
    };
    match kind {
        Kind::TrainingRun | Kind::TrainingStudy => {
            let prefix = if matches!(kind, Kind::TrainingStudy) {
                "/template"
            } else {
                ""
            };
            add(&format!("{prefix}/placementTemplateRef"), Role::Trainer);
            add(
                &format!("{prefix}/materializationPlacementTemplateRef"),
                Role::Materialization,
            );
        }
        Kind::PredictionRun => {
            add("/placementTemplateRef", Role::Predictor);
            add(
                "/materializationPlacementTemplateRef",
                Role::Materialization,
            )
        }
        Kind::InferenceEndpoint => add("/placementTemplateRef", Role::Serving),
        Kind::SnapshotBuild => {
            if spec.pointer("/request/placementTemplateRef").is_some() {
                let role = match spec
                    .pointer("/request/snapshotRef/kind")
                    .and_then(Value::as_str)
                {
                    Some("TableSnapshot") => Role::SnapshotTable,
                    Some("GraphSnapshot") => Role::SnapshotGraph,
                    _ => {
                        return Err(invalid(
                            "spec.request.snapshotRef.kind must identify a table or graph snapshot",
                        ));
                    }
                };
                add("/request/placementTemplateRef", role)
            }
        }
        Kind::SnapshotPreparation => {
            add("/execution/placementTemplateRef", Role::SnapshotTable);
            add("/execution/graphPlacementTemplateRef", Role::SnapshotGraph);
            if let Some(tables) = spec["tables"].as_object() {
                for (alias, intent) in tables {
                    if let Some(reference) = intent.get("placementTemplateRef") {
                        if intent.get("snapshotRef").is_some() {
                            return Err(invalid(format!(
                                "spec.tables.{alias}.placementTemplateRef: reused snapshots create no build"
                            )));
                        }
                        refs.push((
                            format!("spec.tables.{alias}.placementTemplateRef"),
                            Role::SnapshotTable,
                            reference,
                        ));
                    }
                }
            }
        }
        Kind::BallistaCluster => {
            add("/schedulerPlacementTemplateRef", Role::BallistaScheduler);
            add("/executorPlacementTemplateRef", Role::BallistaExecutor);
            add("/probePlacementTemplateRef", Role::BallistaProbe)
        }
        Kind::ArtifactStore => add("/probePlacementTemplateRef", Role::ArtifactStoreProbe),
        _ => {}
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_selections_follow_independent_pod_owners() {
        let training = json!({"template":{"placementTemplateRef":{"name":"gpu"},"materializationPlacementTemplateRef":{"name":"cpu"}}});
        let refs = references(Kind::TrainingStudy, &training).unwrap();
        assert_eq!(
            refs.iter()
                .map(|v| (v.1, v.2["name"].as_str().unwrap()))
                .collect::<Vec<_>>(),
            vec![(Role::Trainer, "gpu"), (Role::Materialization, "cpu")]
        );
        let prep = json!({"execution":{"placementTemplateRef":{"name":"default-table"},"graphPlacementTemplateRef":{"name":"graph"}},
            "tables":{"sales":{"snapshotTemplate":{},"placementTemplateRef":{"name":"sales"}},"existing":{"snapshotRef":{"name":"ready"}}}});
        let refs = references(Kind::SnapshotPreparation, &prep).unwrap();
        assert_eq!(
            refs.iter().map(|v| v.1).collect::<Vec<_>>(),
            vec![
                Role::SnapshotTable,
                Role::SnapshotGraph,
                Role::SnapshotTable
            ]
        );
        assert!(references(Kind::SnapshotPreparation,&json!({"tables":{"existing":{"snapshotRef":{},"placementTemplateRef":{"name":"bad"}}}})).is_err());
        assert!(
            references(
                Kind::TrainingRun,
                &json!({"resources":{"limits":{"cpu":"1"}}})
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn gpu_training_uses_the_cuda_baseline_in_runs_and_studies() {
        let gpu = json!({"resources": {"limits": {"nvidia.com/gpu": "1"}}});
        assert!(requires_cuda(Kind::TrainingRun, &gpu));
        assert!(requires_cuda(
            Kind::TrainingStudy,
            &json!({"template": gpu})
        ));
        assert!(!requires_cuda(Kind::PredictionRun, &gpu));
        assert!(!requires_cuda(Kind::TrainingRun, &json!({})));

        let catalog = Catalog::default();
        let profile = WorkloadPlacementProfile::Arm64;
        let cpu = catalog
            .options(&json!({"images":{"trainerCuda":"  "}}), profile)
            .unwrap()
            .unwrap();
        assert!(cpu.get("cudaTrainerAvailable").is_none());
        let options = catalog
            .options(&json!({"images":{"trainerCuda":"configured"}}), profile)
            .unwrap()
            .unwrap();
        assert_eq!(options["cudaTrainerAvailable"], true);
        let placement = &options["cudaTrainer"]["effective"]["trainer"][""];
        assert_eq!(placement["nodeSelector"]["kubernetes.io/arch"], "amd64");
        assert_eq!(
            placement["tolerations"],
            json!([{"key": "nvidia.com/gpu", "operator": "Exists", "effect": "NoSchedule"}])
        );
        assert_eq!(
            catalog.submission_baseline(profile, Role::Materialization, None, true),
            catalog.baseline(profile, Role::Materialization)
        );
    }

    #[test]
    fn cuda_prediction_only_changes_the_scoring_placement() {
        let spec = json!({"predictorResources":{"requests":{"nvidia.com/gpu":"1"},"limits":{"nvidia.com/gpu":"1"}}});
        assert!(requires_cuda(Kind::PredictionRun, &spec));
        assert!(!requires_cuda(Kind::TrainingRun, &spec));
        let catalog = Catalog::default();
        let profile = WorkloadPlacementProfile::Arm64;
        let cpu = catalog.options(&json!({}), profile).unwrap().unwrap();
        assert!(cpu.get("cudaPredictor").is_none());
        let execution = json!({"images":{"batchPredictorCuda":"configured"}});
        let enabled = catalog.options(&execution, profile).unwrap().unwrap();
        assert_eq!(cpu["effective"], enabled["effective"]);
        let placement = &enabled["cudaPredictor"]["effective"]["predictor"][""];
        assert_eq!(placement["nodeSelector"]["kubernetes.io/arch"], "amd64");
        assert_eq!(placement["tolerations"][0]["key"], "nvidia.com/gpu");
        assert_eq!(
            enabled["effective"]["materialization"][""]["nodeSelector"]["kubernetes.io/arch"],
            "arm64"
        );
        assert_eq!(
            catalog.submission_baseline(profile, Role::Materialization, None, true),
            catalog.baseline(profile, Role::Materialization)
        );
    }

    #[test]
    fn serving_cuda_is_independent_of_batch_and_cpu_placement() {
        let profile = WorkloadPlacementProfile::Arm64;
        let catalog = Catalog::default();
        let endpoint = json!({"resources":{"requests":{"nvidia.com/gpu":"1"},"limits":{"nvidia.com/gpu":"1"}}});
        assert!(requires_cuda(Kind::InferenceEndpoint, &endpoint));
        assert!(!requires_cuda(Kind::PredictionRun, &endpoint));
        let policy = json!({"images":{"batchPredictorCuda":"configured","modelServerCuda":""}});
        assert!(
            catalog
                .options(&policy, profile)
                .unwrap()
                .unwrap()
                .get("cudaServing")
                .is_none()
        );
        let policy = json!({"images":{"modelServerCuda":"configured"}});
        let options = catalog.options(&policy, profile).unwrap().unwrap();
        assert!(options.get("cudaPredictor").is_none());
        let serving = &options["cudaServing"]["effective"]["serving"][""];
        assert_eq!(serving["nodeSelector"]["kubernetes.io/arch"], "amd64");
        assert_eq!(serving["tolerations"][0]["key"], "nvidia.com/gpu");
        assert_eq!(
            options["effective"]["serving"][""]["nodeSelector"]["kubernetes.io/arch"],
            "arm64"
        );
    }

    #[test]
    fn only_explicit_serving_override_changes_serving_baseline() {
        let catalog = Catalog {
            templates: BTreeMap::new(),
            serving_amd64: true,
        };
        let arm = WorkloadPlacementProfile::Arm64;
        let inherited = catalog.options(&json!({}), arm).unwrap().unwrap();
        assert_eq!(
            inherited["effective"]["serving"][""]["nodeSelector"]["kubernetes.io/arch"],
            "amd64"
        );
        assert_eq!(
            inherited["effective"]["trainer"][""]["nodeSelector"]["kubernetes.io/arch"],
            "arm64"
        );
        assert_eq!(
            catalog.baseline(arm, Role::Trainer).node_selector["kubernetes.io/arch"],
            "arm64"
        );
        assert_eq!(
            catalog.baseline(arm, Role::Serving).node_selector["kubernetes.io/arch"],
            "amd64"
        );
        assert_eq!(
            Catalog::default().baseline(arm, Role::Serving),
            catalog.baseline(arm, Role::Trainer)
        );
    }
}
