use kube::{CustomResource, KubeSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    Condition, Failure, LocalObjectReference, PinnedResourceReference, ProducedModelReference,
    ResourceRequirements, TemporalStrategy, TrainingAnchors, TrainingEdgeFanout,
    TrainingForecastOverrides, TrainingModel, TrainingRunReference, TrainingSplit,
    ValidationMetric, WorkflowPhase,
};

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.layers == self.fanout.size() && self.layers >= 1 && self.layers <= 3")]
#[x_kube(
    validation = "!has(self.fanoutByEdge) || self.fanoutByEdge.all(e, e.fanout.size() == self.layers)"
)]
pub struct StudySamplingPlan {
    /// Set the number of graph hops. Use another layer to include more distant neighbors.
    pub layers: i32,
    /// Set the number of neighbors sampled at each hop. Supply one count per layer. Smaller
    /// counts reduce work.
    #[schemars(length(max = 3))]
    pub fanout: Vec<i32>,
    /// For HeteroCountTimeV2, set per-edge counts when relations need different sample sizes.
    /// Supply one entry for every graph edge type, in ascending ID order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 16))]
    pub fanout_by_edge: Option<Vec<TrainingEdgeFanout>>,
}

#[derive(Clone, Debug, Default, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingStudyGrid {
    /// Compare temporal link expert profiles against the template, retaining the template as
    /// a candidate. Each profile replaces the entire experts object. Omitted strengths use
    /// one for the mixture and omitted feature scales use 1000. Keep repeat and discovery
    /// eligibility identical across profiles. Budget one trial per distinct
    /// combination of model settings and seed, including the template.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub expert_plans: Vec<crate::LinkExpertsV1>,
    /// Compare combinations of graph depth and neighbor counts. Keep each layer count and its
    /// fanout together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub sampling_plans: Vec<StudySamplingPlan>,
    /// Compare model widths with different capacity and memory requirements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub hidden_dimensions: Vec<i32>,
    /// Compare optimizer step sizes across otherwise equivalent trials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub learning_rates: Vec<f64>,
    /// Try these dropout probabilities to compare regularization strengths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub dropouts: Vec<f64>,
    /// Try these batch sizes to compare training speed, memory use, and validation results.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub batch_sizes: Vec<i32>,
    /// Try these epoch limits to compare training duration and validation results.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub max_epochs: Vec<i32>,
    /// Compare how long trials wait for validation improvement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub early_stopping_patiences: Vec<i32>,
    /// Compare sampling the latest eligible neighbors with uniform sampling.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub temporal_strategies: Vec<TemporalStrategy>,
    /// Compare the metrics used to choose each trial’s best checkpoint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub validation_metrics: Vec<ValidationMetric>,
}

impl TrainingStudyGrid {
    /// Expert candidates need visible history even when the template has no link settings.
    pub fn validate_expert_plans_for_visibility(
        &self,
        template: Option<&crate::LinkTraining>,
        visibility: Option<&crate::RelationVisibility>,
    ) -> Result<(), &'static str> {
        self.validate_expert_plans(template)?;
        if !self.expert_plans.is_empty()
            && !visibility.is_some_and(|v| {
                v.target_relation == crate::TargetRelationVisibility::HistoricalOnly
            })
        {
            return Err("expertPlans require relationVisibility.targetRelation HistoricalOnly");
        }
        Ok(())
    }

    /// Validate the expert axis against the template before submitting or planning trials.
    pub fn validate_expert_plans(
        &self,
        template: Option<&crate::LinkTraining>,
    ) -> Result<(), &'static str> {
        if self.expert_plans.is_empty() {
            return Ok(());
        }
        if self.expert_plans.len() > 16 {
            return Err("expertPlans supports at most 16 profiles");
        }
        let baseline = template.cloned().unwrap_or_default();
        baseline.validate()?;
        for plan in &self.expert_plans {
            let candidate = crate::LinkTraining {
                experts: Some(*plan),
                ..baseline.clone()
            };
            candidate.validate()?;
            if candidate.eligibility() != baseline.eligibility() {
                return Err(
                    "all study profiles must preserve the template's repeat and discovery eligibility",
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(validation = "self.model.layers == self.model.fanout.size()")]
#[x_kube(
    validation = "!has(self.forecast) || ((!has(self.forecast.forecastLength) || (self.forecast.forecastLength >= 1 && self.forecast.forecastLength <= 10000)) && (!has(self.forecast.lagTimesteps) || self.forecast.lagTimesteps >= 1))"
)]
#[x_kube(
    validation = "!has(self.model.relationVisibility) || self.model.relationVisibility.targetRelation == 'Masked' || has(self.anchors)"
)]
#[x_kube(validation = "!has(self.model.linkTraining) || has(self.anchors)")]
#[x_kube(
    validation = "(has(self.anchors) && self.split.type == 'TemporalRatio') || (!has(self.anchors) && self.split.type == 'HashRatio')"
)]
#[x_kube(
    validation = "!has(self.model.family) || self.model.family != 'IndependentTemporalV1' || (!('nvidia.com/gpu' in self.resources.requests) && (!has(self.resources.limits) || !('nvidia.com/gpu' in self.resources.limits))) || ('nvidia.com/gpu' in self.resources.requests && has(self.resources.limits) && 'nvidia.com/gpu' in self.resources.limits && self.resources.requests['nvidia.com/gpu'] == '1' && self.resources.limits['nvidia.com/gpu'] == '1' && (!has(self.cpuWorkers) || self.cpuWorkers == 1) && has(self.model.linkTraining) && has(self.model.linkTraining.experts) && (!has(self.model.linkTraining.experts.discovery) || self.model.linkTraining.experts.discovery > 0.0))"
)]
#[x_kube(
    validation = "!has(self.model.family) || self.model.family != 'IndependentTemporalV2' || (!('nvidia.com/gpu' in self.resources.requests) && (!has(self.resources.limits) || !('nvidia.com/gpu' in self.resources.limits)))"
)]
pub struct TrainingStudyTemplate {
    /// Selects an approved trainer template for the TrainingRuns created by this study. Set
    /// it once when all trials need the same training node pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_template_ref: Option<crate::PlacementTemplateRef>,
    /// Selects an approved materialization template for preparing the trial inputs. Use it
    /// to run data preparation on a different node pool from the training trials.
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
    /// Every trial and the final run inherit these forecast settings. Omitted fields use
    /// query or runtime defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<TrainingForecastOverrides>,
    /// Size CPU training for the CPUs available to the pod. Omission uses one worker. For CUDA
    /// training, omit this field or set it to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_workers: Option<u32>,
    /// Set Kubernetes resource quantities for the training workload. Size them for this
    /// workload and the namespace quota.
    pub resources: ResourceRequirements,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum StudyObjective {
    ValidationMae,
    ValidationMse,
    ValidationLoss,
    ValidationAccuracy,
    ValidationNdcgAtK,
    ValidationRecallAtK,
    ValidationRepeatRecallAtK,
    ValidationDiscoveryRecallAtK,
    ValidationRepeatPrecisionAtK,
    ValidationDiscoveryPrecisionAtK,
    ValidationRepeatShareAtK,
    ValidationDiscoveryShareAtK,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum StudyConstraintMetric {
    ValidationNdcgAtK,
    ValidationRepeatRecallAtK,
    ValidationDiscoveryRecallAtK,
    ValidationRepeatPrecisionAtK,
    ValidationDiscoveryPrecisionAtK,
    ValidationRepeatShareAtK,
    ValidationDiscoveryShareAtK,
}

impl StudyObjective {
    /// Return the history-dependent ranking metric for a temporal link objective.
    pub fn temporal_metric(&self) -> Option<StudyConstraintMetric> {
        use StudyConstraintMetric as Metric;
        match self {
            Self::ValidationRepeatRecallAtK => Some(Metric::ValidationRepeatRecallAtK),
            Self::ValidationDiscoveryRecallAtK => Some(Metric::ValidationDiscoveryRecallAtK),
            Self::ValidationRepeatPrecisionAtK => Some(Metric::ValidationRepeatPrecisionAtK),
            Self::ValidationDiscoveryPrecisionAtK => Some(Metric::ValidationDiscoveryPrecisionAtK),
            Self::ValidationRepeatShareAtK => Some(Metric::ValidationRepeatShareAtK),
            Self::ValidationDiscoveryShareAtK => Some(Metric::ValidationDiscoveryShareAtK),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum StudyBaseline {
    PersonalFrequency,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "has(self.baseline) == has(self.minRatio) && (has(self.baseline) != (has(self.min) || has(self.max)))"
)]
#[x_kube(validation = "!has(self.min) || !has(self.max) || self.min <= self.max")]
pub struct StudyConstraint {
    /// Choose a final validation score at the query's TOP K. Repeat links have visible
    /// history at the anchor and discovery links do not. Share measures the fraction of
    /// recommendations in that group.
    pub metric: StudyConstraintMetric,
    /// Set an inclusive lower bound on the mean score across seeds, from zero to one.
    /// Omit both absolute bounds when comparing against a baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 1))]
    pub min: Option<f64>,
    /// Set an inclusive upper bound on the mean score across seeds, from zero to one.
    /// Set it at or above min when using both bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 1))]
    pub max: Option<f64>,
    /// Choose PersonalFrequency to compare against the same metric for a ranking based on
    /// visible event counts. Supply minRatio with this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<StudyBaseline>,
    /// Require the mean score to reach this nonnegative multiple of the mean baseline.
    /// For example, use 1.05 to require at least five percent improvement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0))]
    pub min_ratio: Option<f64>,
}

impl StudyConstraint {
    pub fn validate(&self) -> Result<(), &'static str> {
        match (self.baseline, self.min_ratio, self.min, self.max) {
            (Some(_), Some(ratio), None, None) if ratio.is_finite() && ratio >= 0.0 => Ok(()),
            (None, None, min, max)
                if (min.is_some() || max.is_some())
                    && min.is_none_or(|bound| (0.0..=1.0).contains(&bound))
                    && max.is_none_or(|bound| (0.0..=1.0).contains(&bound))
                    && min.zip(max).is_none_or(|(low, high)| low <= high) =>
            {
                Ok(())
            }
            _ => Err(
                "use min and/or max in [0,1] with min <= max, or baseline and a finite nonnegative minRatio",
            ),
        }
    }
}

/// Define the training template, candidate parameters, objective, and trial budget to compare
/// related runs.
#[derive(CustomResource, Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[kube(
    group = "ml.prokrust.ai",
    version = "v1beta1",
    kind = "TrainingStudy",
    doc = "Runs a set of training trials from a template, parameter grid, and seeds, and compares them against an objective.",
    plural = "trainingstudies",
    namespaced,
    status = "TrainingStudyStatus",
    validation = "!has(oldSelf.status) || !has(oldSelf.status.outputs) || !has(oldSelf.status.outputs.model) || (has(self.status) && has(self.status.outputs) && has(self.status.outputs.model) && self.status.outputs.model == oldSelf.status.outputs.model)",
    validation = "self.spec.template == oldSelf.spec.template && self.spec.objective == oldSelf.spec.objective && self.spec.seeds == oldSelf.spec.seeds && self.spec.grid == oldSelf.spec.grid && self.spec.maxTrials == oldSelf.spec.maxTrials && self.spec.maxConcurrentTrials == oldSelf.spec.maxConcurrentTrials && has(self.spec.constraints) == has(oldSelf.spec.constraints) && (!has(self.spec.constraints) || self.spec.constraints == oldSelf.spec.constraints)",
    validation = "!has(oldSelf.spec.control) || (has(self.spec.control) && self.spec.control == oldSelf.spec.control)",
    printcolumn(name = "Phase", type_ = "string", json_path = ".status.phase"),
    printcolumn(
        name = "Age",
        type_ = "date",
        json_path = ".metadata.creationTimestamp"
    )
)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.maxTrials >= 1 && self.maxTrials <= 16 && self.maxConcurrentTrials >= 1 && self.maxConcurrentTrials <= self.maxTrials"
)]
#[x_kube(
    validation = "self.seeds.size() >= 1 && self.seeds.size() <= 16 && self.seeds.all(s, s.matches('^(0|[1-9][0-9]*)$'))"
)]
#[x_kube(validation = "self.seeds.all(s, self.seeds.filter(x, x == s).size() == 1)")]
#[x_kube(
    validation = "(has(self.template.anchors) && self.template.split.type == 'TemporalRatio') || (!has(self.template.anchors) && self.template.split.type == 'HashRatio')"
)]
#[x_kube(
    validation = "!has(self.template.model.linkTraining) || !has(self.template.model.linkTraining.loss) || self.template.model.linkTraining.loss != 'BprWithBce' || (has(self.template.model.validationMetric) && self.template.model.validationMetric in ['NdcgAtK', 'RecallAtK'] && (!has(self.grid.validationMetrics) || self.grid.validationMetrics.all(m, m in ['NdcgAtK', 'RecallAtK'])))"
)]
#[x_kube(
    validation = "!has(self.grid.expertPlans) || self.grid.expertPlans.size() == 0 || (has(self.template.anchors) && has(self.template.model.relationVisibility) && self.template.model.relationVisibility.targetRelation == 'HistoricalOnly')"
)]
#[x_kube(
    validation = "!has(self.template.model.family) || !(self.template.model.family in ['IndependentTemporalV1', 'IndependentTemporalV2']) || ((!has(self.grid.validationMetrics) || self.grid.validationMetrics.all(m, m == 'NdcgAtK')) && (!has(self.grid.expertPlans) || self.grid.expertPlans.all(p, has(p.repeat) || has(p.discovery) || has(p.seasonality))))"
)]
#[x_kube(
    validation = "!has(self.template.model.family) || self.template.model.family != 'IndependentTemporalV1' || !('nvidia.com/gpu' in self.template.resources.requests) || !has(self.grid.expertPlans) || self.grid.expertPlans.all(profile, !has(profile.discovery) || profile.discovery > 0.0)"
)]
#[x_kube(
    validation = "((!has(self.constraints) || self.constraints.size() == 0) && self.objective in ['ValidationMae', 'ValidationMse', 'ValidationLoss', 'ValidationAccuracy', 'ValidationNdcgAtK', 'ValidationRecallAtK']) || (has(self.template.anchors) && has(self.template.model.relationVisibility) && self.template.model.relationVisibility.targetRelation == 'HistoricalOnly')"
)]
pub struct TrainingStudySpec {
    /// Set the baseline configuration inherited by the trial runs. Use the grid to vary
    /// selected settings.
    pub template: TrainingStudyTemplate,
    /// Rank candidates by their mean validation score across seeds, independently of the
    /// metric used to select each checkpoint. Minimize loss and error scores or maximize
    /// accuracy. For category ranking and link prediction, ValidationNdcgAtK and
    /// ValidationRecallAtK maximize the final validation ranking score at the query's TOP K.
    /// For temporal links with HistoricalOnly visibility, maximize repeat or discovery
    /// precision, recall or recommendation share. Undefined scores exclude a candidate.
    pub objective: StudyObjective,
    /// Require every bound to hold before comparing candidates by objective. Use only for
    /// temporal link prediction with HistoricalOnly visibility. Trials still run for all
    /// seeds. Missing scores or an undefined baseline ratio exclude the candidate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 8))]
    pub constraints: Vec<StudyConstraint>,
    /// Run each candidate with these seeds. Use several seeds to measure how results vary
    /// between runs.
    #[schemars(length(max = 16))]
    pub seeds: Vec<String>,
    /// List the settings to compare across trials. Keep other training settings in the
    /// template.
    pub grid: TrainingStudyGrid,
    /// Cap the total number of trials across candidates and seeds. Use it to bound the study
    /// budget.
    pub max_trials: i32,
    /// Limit the trials allowed to run at the same time. Increase this limit when the cluster
    /// can run more training jobs.
    #[serde(default = "default_max_concurrent_trials")]
    pub max_concurrent_trials: i32,
    /// Request deletion of the reviewed child runs when retiring the study. Admission
    /// verifies the requester and rejects this one-time command while a child-creation
    /// reservation is outstanding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<TrainingStudyControl>,
}

impl TrainingStudySpec {
    /// Validate the final candidate selection rules without changing checkpoint selection.
    pub fn validate_selection(&self) -> Result<(), &'static str> {
        if self.constraints.len() > 8 {
            return Err("a study supports at most 8 constraints");
        }
        if (!self.constraints.is_empty() || self.objective.temporal_metric().is_some())
            && (self.template.anchors.is_none()
                || !self
                    .template
                    .model
                    .relation_visibility
                    .as_ref()
                    .is_some_and(|v| {
                        v.target_relation == crate::TargetRelationVisibility::HistoricalOnly
                    }))
        {
            return Err(
                "constraints and repeat or discovery objectives require temporal anchors and relationVisibility.targetRelation HistoricalOnly",
            );
        }
        self.constraints
            .iter()
            .try_for_each(StudyConstraint::validate)
    }
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingStudyControl {
    /// Supply the reviewed study and child identities to request deletion of those runs.
    pub delete_children: StudyDeleteChildrenIntent,
}

#[derive(Clone, Debug, Deserialize, KubeSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[x_kube(
    validation = "self.children.all(c, c.name != '' && c.uid != '' && self.children.filter(other, other.name == c.name).size() == 1 && self.children.filter(other, other.uid == c.uid).size() == 1)"
)]
pub struct StudyDeleteChildrenIntent {
    /// Identify this deletion request. Reuse the request ID when retrying the same intent.
    #[schemars(length(min = 8, max = 64))]
    pub request_id: String,
    /// Copy the study UID so the request applies to this instance of the study.
    #[schemars(length(min = 1, max = 128))]
    pub study_uid: String,
    /// Copy the study resource version that you reviewed for the deletion decision.
    #[schemars(length(min = 1, max = 128))]
    pub reviewed_resource_version: String,
    /// List the exact child runs approved for deletion. Build the list from the reviewed study.
    #[schemars(length(max = 16))]
    pub children: Vec<TrainingRunReference>,
}

/// Persisted before the only POST for this reservation. An uncertain POST must
/// remain reserved until its exact child is observed or failure is definitive.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyTrialReservation {
    #[schemars(pattern(r"^sha256:[0-9a-f]{64}$"))]
    pub reservation_id: String,
    pub name: String,
    pub candidate_index: u32,
    pub seed: String,
    pub spec_digest: String,
}

fn default_max_concurrent_trials() -> i32 {
    1
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum TrainingStudyPhase {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyPinnedInputs {
    pub query: PinnedResourceReference,
    pub graph_snapshot: PinnedResourceReference,
    pub policy: PinnedResourceReference,
    pub environment_digest: String,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyConstraintScore {
    /// Final validation score for this seed. An absent score is undefined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Corresponding reference score for relative comparisons, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyCandidateExclusion {
    /// Index identifying the candidate across all seeds.
    pub candidate_index: u32,
    /// Missing scores, incomplete trials or unmet bounds preventing selection.
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyTrialStatus {
    pub candidate_index: u32,
    pub seed: String,
    pub training_run: TrainingRunReference,
    pub phase: WorkflowPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_score: Option<f64>,
    /// Final validation scores in the same order as the study constraints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 8))]
    pub constraint_scores: Vec<StudyConstraintScore>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ref: Option<ProducedModelReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyWinner {
    pub candidate_index: u32,
    pub mean_validation_score: f64,
    pub training_run: TrainingRunReference,
    pub model_ref: ProducedModelReference,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StudyPlannedTrial {
    pub candidate_index: u32,
    pub seed: String,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrainingStudyStatus {
    /// Reference to the resolved study inputs. Use it to identify the execution inputs shared
    /// by the study’s trials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_input_ref: Option<crate::ArtifactReference>,
    /// Published output references. Use these to select a result by identity after the workload
    /// succeeds.
    #[serde(default)]
    pub outputs: crate::ModelOutputs,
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
    pub phase: Option<TrainingStudyPhase>,
    /// Controller checks for this resource. Read the type, status, reason, and observed
    /// generation to diagnose the current state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// Input identities selected for the study. Use them to determine which inputs its trials
    /// share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_inputs: Option<StudyPinnedInputs>,
    /// Per-trial progress and outcomes recorded by the study. Compare these when investigating
    /// missing or failed trials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trials: Vec<StudyTrialStatus>,
    /// Candidates excluded from final ranking. Inspect the reasons when fewer candidates
    /// qualify than expected or no winner is selected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_exclusions: Vec<StudyCandidateExclusion>,
    /// Number of trials in the study plan. Compare with reported trials to follow study
    /// progress.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planned_trials: Vec<StudyPlannedTrial>,
    /// Trial the controller is preparing to create. Inspect it while a study waits for the next
    /// child run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_trial: Option<StudyTrialReservation>,
    /// Selected trial for the study objective. Inspect its model output before using it for
    /// inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner: Option<StudyWinner>,
    /// Recorded failure details. Inspect the reason and message to locate the failed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}
