use serde::{Deserialize, Serialize};
/// Validation coverage over the complete ranking population, including empty labels.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RankingDiagnosticsV2 {
    pub k: u32,
    pub rows: u64,
    pub nonempty_rows: u64,
    pub hits: u64,
    pub expected_random_hits: f64,
    pub recall_at_k_nonempty: Option<f64>,
    pub lift_over_random: Option<f64>,
    pub distinct_positive_pairs: u64,
    pub seen_training_pairs: u64,
    pub cohorts: RankingCohortsV2,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporal: Option<TemporalRankingV2>,
}

/// Source cohorts are disjoint and classified using the training split only.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RankingCohortsV2 {
    pub training_positive: RankingCohortV2,
    pub training_negative_only: RankingCohortV2,
    pub new_source: RankingCohortV2,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RankingCohortV2 {
    pub rows: u64,
    pub nonempty_rows: u64,
    pub hits: u64,
    pub recall_at_k_nonempty: Option<f64>,
}

/// Distinct eligible targets per cutoff, summed over all evaluated rows.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RankingGroupV2 {
    pub relevant: u64,
    pub recommended: u64,
    pub hits: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonalFrequencyV2 {
    pub version: u32,
    pub ndcg_at_k: f64,
    pub repeat: RankingGroupV2,
    pub discovery: RankingGroupV2,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalRankingV2 {
    pub repeat: RankingGroupV2,
    pub discovery: RankingGroupV2,
    pub personal_frequency: PersonalFrequencyV2,
}
