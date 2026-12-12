use std::collections::{BTreeMap, BTreeSet};

use k8s_openapi::api::core::v1::{
    Affinity, NodeSelectorRequirement, NodeSelectorTerm, PodAffinityTerm, Toleration,
    WeightedPodAffinityTerm,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{PolicyExecution, common::dns_label};

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "camelCase")]
pub enum PlacementRole {
    Trainer,
    Materialization,
    Predictor,
    SnapshotTable,
    SnapshotGraph,
    Serving,
    BallistaScheduler,
    BallistaExecutor,
    BallistaProbe,
    ArtifactStoreProbe,
    ConnectorRuntime,
    ConnectorProbe,
}

/// Selects a named placement template approved for the requested Pod role. Omit an explicit
/// reference to use the workspace role default, if one exists.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlacementTemplateRef {
    /// Name of a template in spec.execution.placementTemplates of the workspace
    /// ProkrustPolicy. Its allowedRoles must include the requesting Pod role.
    #[schemars(length(min = 1, max = 63), pattern(r"^[a-z0-9]([-a-z0-9]*[a-z0-9])?$"))]
    pub name: String,
}

/// Kubernetes scheduling constraints for Pods. The operator combines the selected template
/// with installation placement.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PodPlacement {
    /// Requires matching Kubernetes node labels in addition to the installation selector.
    /// Use a label from the intended node pool. Conflicting values for an installation
    /// label are rejected.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_selector: BTreeMap<String, String>,
    /// Adds Kubernetes tolerations for eligible tainted nodes. Use a toleration to let a
    /// Pod run on a dedicated pool. It cannot extend an installation NoExecute eviction
    /// deadline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tolerations: Vec<Toleration>,
    /// Adds Kubernetes node or Pod affinity rules to installation placement. Use required
    /// rules for a scheduling constraint or preferred rules for a preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affinity: Option<Affinity>,
}

/// A named group of Kubernetes scheduling rules and the Pod roles permitted to use them.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlacementTemplate {
    /// Lists the distinct Pod roles that may select this template. Include each role that
    /// needs the scheduling rules, such as trainer or snapshotGraph.
    #[schemars(length(min = 1, max = 12))]
    pub allowed_roles: Vec<PlacementRole>,
    /// Scheduling rules added to installation placement for the permitted roles.
    #[serde(flatten)]
    pub placement: PodPlacement,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResolvedPlacement {
    pub role: PlacementRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_ref: Option<PlacementTemplateRef>,
    pub placement: PodPlacement,
}

fn label_value(value: &str) -> bool {
    let b = value.as_bytes();
    b.is_empty()
        || (b.len() <= 63
            && b[0].is_ascii_alphanumeric()
            && b[b.len() - 1].is_ascii_alphanumeric()
            && b.iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')))
}

fn label_key(key: &str) -> bool {
    let name = if let Some((prefix, name)) = key.split_once('/') {
        if prefix.len() > 253 || !prefix.split('.').all(dns_label) {
            return false;
        }
        name
    } else {
        key
    };
    !name.is_empty() && label_value(name)
}

fn expression(key: &str, op: &str, vals: &[String], numeric: bool) -> bool {
    label_key(key)
        && vals.iter().all(|v| label_value(v))
        && match op {
            "In" | "NotIn" => !vals.is_empty(),
            "Exists" | "DoesNotExist" => vals.is_empty(),
            "Lt" | "Gt" if numeric => vals.len() == 1 && vals[0].parse::<i64>().is_ok(),
            _ => false,
        }
}

fn validate_node_term(term: &NodeSelectorTerm) -> Result<(), String> {
    let expressions = term.match_expressions.as_deref().unwrap_or_default();
    if term.match_fields.as_ref().is_some_and(|v| !v.is_empty()) || expressions.is_empty() {
        return Err("use nonempty matchExpressions on node labels".into());
    }
    for (i, e) in expressions.iter().enumerate() {
        if !expression(
            &e.key,
            &e.operator,
            e.values.as_deref().unwrap_or_default(),
            true,
        ) {
            return Err(format!(
                "matchExpressions[{i}]: invalid key, operator or values"
            ));
        }
    }
    Ok(())
}

fn validate_pod_term(term: &PodAffinityTerm) -> Result<(), String> {
    if term.namespace_selector.is_some()
        || term.namespaces.as_ref().is_some_and(|ns| !ns.is_empty())
    {
        return Err("only the workload namespace is permitted".into());
    }
    if !matches!(
        term.topology_key.as_str(),
        "kubernetes.io/hostname" | "topology.kubernetes.io/zone" | "topology.kubernetes.io/region"
    ) {
        return Err("topologyKey must select hostname, zone or region".into());
    }
    if term.match_label_keys.is_some() || term.mismatch_label_keys.is_some() {
        return Err("dynamic matchLabelKeys and mismatchLabelKeys are unsupported".into());
    }
    let selector = term
        .label_selector
        .as_ref()
        .ok_or("labelSelector is required")?;
    if let Some(labels) = &selector.match_labels
        && !labels.iter().all(|(k, v)| label_key(k) && label_value(v))
    {
        return Err("labelSelector.matchLabels: invalid label".into());
    }
    for (i, e) in selector.match_expressions.iter().flatten().enumerate() {
        if !expression(
            &e.key,
            &e.operator,
            e.values.as_deref().unwrap_or_default(),
            false,
        ) {
            return Err(format!(
                "labelSelector.matchExpressions[{i}]: invalid key, operator or values"
            ));
        }
    }
    Ok(())
}

fn pod_terms(
    path: &str,
    required: Option<&Vec<PodAffinityTerm>>,
    preferred: Option<&Vec<WeightedPodAffinityTerm>>,
) -> Result<(), String> {
    for (i, t) in required.into_iter().flatten().enumerate() {
        validate_pod_term(t).map_err(|e| {
            format!("{path}.requiredDuringSchedulingIgnoredDuringExecution[{i}]: {e}")
        })?;
    }
    for (i, t) in preferred.into_iter().flatten().enumerate() {
        if !(1..=100).contains(&t.weight) {
            return Err(format!(
                "{path}.preferredDuringSchedulingIgnoredDuringExecution[{i}].weight: expected 1..100"
            ));
        }
        validate_pod_term(&t.pod_affinity_term).map_err(|e| {
            format!("{path}.preferredDuringSchedulingIgnoredDuringExecution[{i}]: {e}")
        })?;
    }
    Ok(())
}

fn validate_affinity(affinity: &Affinity) -> Result<(), String> {
    if let Some(node) = &affinity.node_affinity {
        if let Some(required) = &node.required_during_scheduling_ignored_during_execution {
            if required.node_selector_terms.is_empty() {
                return Err("nodeAffinity.requiredDuringSchedulingIgnoredDuringExecution.nodeSelectorTerms: empty".into());
            }
            for (i, t) in required.node_selector_terms.iter().enumerate() {
                validate_node_term(t).map_err(|e| format!("nodeAffinity.requiredDuringSchedulingIgnoredDuringExecution.nodeSelectorTerms[{i}]: {e}"))?;
            }
        }
        for (i, t) in node
            .preferred_during_scheduling_ignored_during_execution
            .iter()
            .flatten()
            .enumerate()
        {
            if !(1..=100).contains(&t.weight) {
                return Err(format!(
                    "nodeAffinity.preferredDuringSchedulingIgnoredDuringExecution[{i}].weight: expected 1..100"
                ));
            }
            validate_node_term(&t.preference).map_err(|e| {
                format!("nodeAffinity.preferredDuringSchedulingIgnoredDuringExecution[{i}]: {e}")
            })?;
        }
    }
    if let Some(p) = &affinity.pod_affinity {
        pod_terms(
            "podAffinity",
            p.required_during_scheduling_ignored_during_execution
                .as_ref(),
            p.preferred_during_scheduling_ignored_during_execution
                .as_ref(),
        )?;
    }
    if let Some(p) = &affinity.pod_anti_affinity {
        pod_terms(
            "podAntiAffinity",
            p.required_during_scheduling_ignored_during_execution
                .as_ref(),
            p.preferred_during_scheduling_ignored_during_execution
                .as_ref(),
        )?;
    }
    Ok(())
}

impl PlacementTemplate {
    pub fn validate(&self) -> Result<(), String> {
        if self.allowed_roles.is_empty()
            || self.allowed_roles.iter().collect::<BTreeSet<_>>().len() != self.allowed_roles.len()
        {
            return Err("allowedRoles: require one or more distinct pod roles".into());
        }
        for (k, v) in &self.placement.node_selector {
            if !label_key(k) || !label_value(v) {
                return Err(format!("nodeSelector[{k}]: invalid label"));
            }
        }
        for (i, t) in self.placement.tolerations.iter().enumerate() {
            let key = t.key.as_deref().unwrap_or_default();
            let value = t.value.as_deref().unwrap_or_default();
            let effect = t.effect.as_deref().unwrap_or_default();
            let operator = t.operator.as_deref().unwrap_or("Equal");
            if !label_key(key)
                || !matches!(effect, "NoSchedule" | "PreferNoSchedule" | "NoExecute")
                || !match operator {
                    "Equal" => label_value(value),
                    "Exists" => value.is_empty(),
                    _ => false,
                }
                || t.toleration_seconds
                    .is_some_and(|s| s < 0 || effect != "NoExecute")
            {
                return Err(format!(
                    "tolerations[{i}]: invalid key, value, operator, effect or duration"
                ));
            }
        }
        if let Some(a) = &self.placement.affinity {
            validate_affinity(a).map_err(|e| format!("affinity.{e}"))?;
        }
        validate_required_terms(&self.placement)
    }
}

/// Validate all policy entries, including defaults for roles without a current workload.
pub fn validate_placement_policy(execution: &PolicyExecution) -> Result<(), String> {
    for (name, template) in &execution.placement_templates {
        if !dns_label(name) {
            return Err(format!("placementTemplates[{name}]: expected a DNS label"));
        }
        template
            .validate()
            .map_err(|e| format!("placementTemplates[{name}].{e}"))?;
    }
    for (role, r) in &execution.placement_defaults {
        selected_template(&execution.placement_templates, *role, r)?;
    }
    Ok(())
}

fn selected_template<'a>(
    templates: &'a BTreeMap<String, PlacementTemplate>,
    role: PlacementRole,
    reference: &PlacementTemplateRef,
) -> Result<&'a PlacementTemplate, String> {
    let name = &reference.name;
    if !dns_label(name) {
        return Err("placementTemplateRef.name: expected a DNS label".into());
    }
    let template = templates
        .get(name)
        .ok_or_else(|| format!("placementTemplateRef.name: unknown template {name}"))?;
    if !template.allowed_roles.contains(&role) {
        return Err(format!(
            "placementTemplateRef.name: {name} does not allow {role:?}"
        ));
    }
    Ok(template)
}

// Requirements in one term are conjunctive. An absent label satisfies NotIn.
fn satisfiable(selector: Option<&String>, requirements: &[&NodeSelectorRequirement]) -> bool {
    let mut candidates: Option<BTreeSet<&str>> = selector.map(|s| BTreeSet::from([s.as_str()]));
    let mut excluded = BTreeSet::new();
    let mut absent = false;
    let mut present = selector.is_some();
    let mut numeric = false;
    let mut low = 0;
    let mut high = i64::MAX;
    for e in requirements {
        let values = e.values.as_deref().unwrap_or_default();
        match e.operator.as_str() {
            "DoesNotExist" => absent = true,
            "Exists" => present = true,
            "NotIn" => excluded.extend(values.iter().map(String::as_str)),
            "In" => {
                present = true;
                let allowed: BTreeSet<_> = values.iter().map(String::as_str).collect();
                if let Some(set) = &mut candidates {
                    set.retain(|v| allowed.contains(v));
                } else {
                    candidates = Some(allowed);
                }
            }
            "Gt" | "Lt" => {
                numeric = true;
                present = true;
                let Some(n) = values.first().and_then(|v| v.parse::<i64>().ok()) else {
                    return false;
                };
                if e.operator == "Gt" {
                    let Some(n) = n.checked_add(1) else {
                        return false;
                    };
                    low = low.max(n);
                } else {
                    let Some(n) = n.checked_sub(1) else {
                        return false;
                    };
                    high = high.min(n);
                }
            }
            _ => return false,
        }
    }
    if absent && present || low > high {
        return false;
    }
    candidates.is_none_or(|s| {
        s.iter().any(|v| {
            !excluded.contains(v)
                && (!numeric || v.parse::<i64>().is_ok_and(|n| n >= low && n <= high))
        })
    })
}

fn validate_required_terms(placement: &PodPlacement) -> Result<(), String> {
    if let Some(required) = placement
        .affinity
        .as_ref()
        .and_then(|a| a.node_affinity.as_ref())
        .and_then(|n| {
            n.required_during_scheduling_ignored_during_execution
                .as_ref()
        })
    {
        let possible = required.node_selector_terms.iter().any(|term| {
            if term.match_expressions.as_ref().is_none_or(Vec::is_empty)
                && term.match_fields.as_ref().is_none_or(Vec::is_empty)
            {
                return false;
            }
            let mut by_key: BTreeMap<&str, Vec<_>> = BTreeMap::new();
            for e in term.match_expressions.iter().flatten() {
                by_key.entry(&e.key).or_default().push(e);
            }
            by_key
                .iter()
                .all(|(k, es)| satisfiable(placement.node_selector.get(*k), es))
        });
        if !possible {
            return Err(
                "affinity.nodeAffinity: required terms conflict with effective node selection"
                    .into(),
            );
        }
    }
    Ok(())
}

fn append_unique<T: Clone + PartialEq>(base: &mut Option<Vec<T>>, extra: &Option<Vec<T>>) {
    if let Some(extra) = extra {
        let list = base.get_or_insert_with(Vec::new);
        for item in extra {
            if !list.contains(item) {
                list.push(item.clone());
            }
        }
    }
}

// Each required node selector is an OR of terms. To preserve both sets of
// constraints, take their conjunction (distribute AND over OR).
fn merge_affinity(base: &mut Affinity, extra: &Affinity) -> Result<(), String> {
    if let Some(node) = &extra.node_affinity {
        let current = base.node_affinity.get_or_insert_with(Default::default);
        append_unique(
            &mut current.preferred_during_scheduling_ignored_during_execution,
            &node.preferred_during_scheduling_ignored_during_execution,
        );
        if let Some(extra) = &node.required_during_scheduling_ignored_during_execution {
            match &mut current.required_during_scheduling_ignored_during_execution {
                None => {
                    current.required_during_scheduling_ignored_during_execution =
                        Some(extra.clone())
                }
                Some(required) if required != extra => {
                    if required
                        .node_selector_terms
                        .len()
                        .saturating_mul(extra.node_selector_terms.len())
                        > 256
                    {
                        return Err(
                            "affinity.nodeAffinity: more than 256 combined required terms".into(),
                        );
                    }
                    let mut terms = Vec::new();
                    for left in &required.node_selector_terms {
                        // Empty Kubernetes selector terms match no nodes.
                        if left.match_expressions.as_ref().is_none_or(Vec::is_empty)
                            && left.match_fields.as_ref().is_none_or(Vec::is_empty)
                        {
                            continue;
                        }
                        for right in &extra.node_selector_terms {
                            let mut term = left.clone();
                            append_unique(&mut term.match_expressions, &right.match_expressions);
                            append_unique(&mut term.match_fields, &right.match_fields);
                            terms.push(term);
                        }
                    }
                    required.node_selector_terms = terms;
                }
                Some(_) => {}
            }
        }
    }
    if let Some(p) = &extra.pod_affinity {
        let current = base.pod_affinity.get_or_insert_with(Default::default);
        append_unique(
            &mut current.required_during_scheduling_ignored_during_execution,
            &p.required_during_scheduling_ignored_during_execution,
        );
        append_unique(
            &mut current.preferred_during_scheduling_ignored_during_execution,
            &p.preferred_during_scheduling_ignored_during_execution,
        );
    }
    if let Some(p) = &extra.pod_anti_affinity {
        let current = base.pod_anti_affinity.get_or_insert_with(Default::default);
        append_unique(
            &mut current.required_during_scheduling_ignored_during_execution,
            &p.required_during_scheduling_ignored_during_execution,
        );
        append_unique(
            &mut current.preferred_during_scheduling_ignored_during_execution,
            &p.preferred_during_scheduling_ignored_during_execution,
        );
    }
    Ok(())
}

// Kubernetes combines tolerations disjunctively. A second matching toleration
// must not extend an installation's finite eviction deadline.
fn extends_eviction_deadline(base: &Toleration, extra: &Toleration) -> bool {
    let Some(limit) = base.toleration_seconds else {
        return false;
    };
    if extra.effect.as_deref() != Some("NoExecute")
        || !matches!(base.effect.as_deref(), None | Some("" | "NoExecute"))
        || extra
            .toleration_seconds
            .is_some_and(|seconds| seconds <= limit)
    {
        return false;
    }
    let base_key = base.key.as_deref().unwrap_or_default();
    let same_key = base_key.is_empty() || base.key == extra.key;
    let overlapping_values = base.operator.as_deref() == Some("Exists")
        || extra.operator.as_deref() == Some("Exists")
        || base.value.as_deref().unwrap_or_default() == extra.value.as_deref().unwrap_or_default();
    same_key && overlapping_values
}

/// Resolve an administrator-approved template against immutable installation placement.
/// The caller authenticates the template definition against the installation's allowlist.
pub fn resolve_placement(
    execution: &PolicyExecution,
    role: PlacementRole,
    explicit: Option<&PlacementTemplateRef>,
    installation: &PodPlacement,
) -> Result<ResolvedPlacement, String> {
    resolve_template(
        &execution.placement_templates,
        &execution.placement_defaults,
        role,
        explicit,
        installation,
    )
}

fn resolve_template(
    templates: &BTreeMap<String, PlacementTemplate>,
    defaults: &BTreeMap<PlacementRole, PlacementTemplateRef>,
    role: PlacementRole,
    explicit: Option<&PlacementTemplateRef>,
    installation: &PodPlacement,
) -> Result<ResolvedPlacement, String> {
    let reference = explicit.or_else(|| defaults.get(&role));
    let mut placement = installation.clone();
    if let Some(r) = reference {
        let template = selected_template(templates, role, r)?;
        template
            .validate()
            .map_err(|e| format!("placementTemplates[{}].{e}", r.name))?;
        for (k, v) in &template.placement.node_selector {
            if placement.node_selector.get(k).is_some_and(|old| old != v) {
                return Err(format!(
                    "nodeSelector[{k}]: conflicts with installation selector"
                ));
            }
            placement.node_selector.insert(k.clone(), v.clone());
        }
        for (i, t) in template.placement.tolerations.iter().enumerate() {
            if installation
                .tolerations
                .iter()
                .any(|base| extends_eviction_deadline(base, t))
            {
                return Err(format!(
                    "tolerations[{i}]: would extend installation NoExecute deadline"
                ));
            }
            if !placement.tolerations.contains(t) {
                placement.tolerations.push(t.clone());
            }
        }
        if let Some(a) = &template.placement.affinity {
            merge_affinity(placement.affinity.get_or_insert_with(Default::default), a)?;
        }
        validate_required_terms(&placement)?;
    }
    Ok(ResolvedPlacement {
        role,
        template_ref: reference.cloned(),
        placement,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn placement(value: Value) -> PodPlacement {
        serde_json::from_value(value).unwrap()
    }
    fn reference(name: &str) -> PlacementTemplateRef {
        PlacementTemplateRef {
            name: name.to_owned(),
        }
    }
    fn template(mut value: Value) -> PlacementTemplate {
        value["allowedRoles"] = json!(["trainer"]);
        serde_json::from_value(value).unwrap()
    }
    fn required(op: &str, vals: &[&str]) -> Value {
        json!({"nodeAffinity":{"requiredDuringSchedulingIgnoredDuringExecution":{"nodeSelectorTerms":[{"matchExpressions":[{"key":"pool","operator":op,"values":vals}]}]}}})
    }
    #[test]
    fn shared_resolution_fixtures() {
        let fixture: Value =
            serde_json::from_str(include_str!("../fixtures/placement-resolution.json")).unwrap();
        let templates = serde_json::from_value(fixture["templates"].clone()).unwrap();
        let defaults = serde_json::from_value(fixture["defaults"].clone()).unwrap();
        let installation = placement(fixture["installation"].clone());
        for case in fixture["cases"].as_array().unwrap() {
            let role = serde_json::from_value(case["role"].clone()).unwrap();
            let explicit: Option<PlacementTemplateRef> =
                serde_json::from_value(case["explicit"].clone()).unwrap();
            let result = resolve_template(
                &templates,
                &defaults,
                role,
                explicit.as_ref(),
                &installation,
            );
            if let Some(error) = case["errorContains"].as_str() {
                assert!(result.unwrap_err().contains(error), "{case}");
            } else {
                assert_eq!(
                    serde_json::to_value(result.unwrap()).unwrap(),
                    case["expected"]
                );
            }
        }
    }

    #[test]
    fn precedence_unknown_disallowed_and_frozen_results() {
        let r = reference("cpu");
        let mut templates = BTreeMap::from([
            (
                "cpu".into(),
                template(json!({"nodeSelector":{"pool":"cpu"}})),
            ),
            (
                "gpu".into(),
                template(json!({"nodeSelector":{"pool":"gpu"}})),
            ),
        ]);
        let defaults = BTreeMap::from([(PlacementRole::Trainer, r.clone())]);
        let baseline = placement(
            json!({"nodeSelector":{"kubernetes.io/arch":"amd64"},"tolerations":[{"operator":"Exists"}]}),
        );
        let role = PlacementRole::Trainer;
        let inherited = resolve_template(&templates, &defaults, role, None, &baseline).unwrap();
        assert_eq!(inherited.template_ref, Some(r.clone()));
        let frozen = resolve_template(
            &templates,
            &defaults,
            role,
            Some(&reference("gpu")),
            &baseline,
        )
        .unwrap();
        templates
            .get_mut("gpu")
            .unwrap()
            .placement
            .node_selector
            .clear();
        assert_eq!(frozen.placement.node_selector["pool"], "gpu");
        assert_eq!(
            frozen.placement.node_selector["kubernetes.io/arch"],
            "amd64"
        );
        assert_eq!(frozen.placement.tolerations, baseline.tolerations);
        assert_eq!(
            resolve_template(
                &templates,
                &defaults,
                PlacementRole::Serving,
                None,
                &baseline
            )
            .unwrap()
            .placement,
            baseline
        );
        assert!(
            resolve_template(
                &templates,
                &defaults,
                PlacementRole::Serving,
                Some(&r),
                &baseline
            )
            .unwrap_err()
            .contains("does not allow")
        );
        assert!(
            resolve_template(
                &templates,
                &defaults,
                role,
                Some(&reference("missing")),
                &baseline
            )
            .unwrap_err()
            .contains("unknown")
        );
        assert!(
            resolve_template(
                &templates,
                &defaults,
                role,
                Some(&reference("bad/name")),
                &baseline
            )
            .unwrap_err()
            .contains("DNS")
        );
    }
    #[test]
    fn installation_constraints_remain_conjunctive() {
        let resolve = |base: Value, extra: Value| {
            resolve_template(
                &BTreeMap::from([("chosen".into(), template(extra))]),
                &BTreeMap::new(),
                PlacementRole::Trainer,
                Some(&reference("chosen")),
                &placement(base),
            )
        };
        assert!(
            resolve(
                json!({"nodeSelector":{"pool":"cpu"}}),
                json!({"nodeSelector":{"pool":"gpu"}})
            )
            .is_err()
        );
        assert!(
            resolve(
                json!({"nodeSelector":{"pool":"cpu"}}),
                json!({"affinity":required("In",&["gpu"])})
            )
            .is_err()
        );
        assert!(
            resolve(
                json!({"affinity":required("In",&["cpu"])}),
                json!({"affinity":required("NotIn",&["cpu"])})
            )
            .is_err()
        );
        assert!(
            resolve(
                json!({"affinity":required("Exists",&[])}),
                json!({"affinity":required("DoesNotExist",&[])})
            )
            .is_err()
        );
        assert!(
            resolve(
                json!({"affinity":required("Gt",&["1"])}),
                json!({"affinity":required("Lt",&["2"])})
            )
            .is_err()
        );
        let effective = resolve(
            json!({"affinity":required("In",&["cpu","gpu"])}),
            json!({"affinity":required("NotIn",&["gpu"])}),
        )
        .unwrap();
        let merged = serde_json::to_value(effective.placement).unwrap();
        assert_eq!(merged.pointer("/affinity/nodeAffinity/requiredDuringSchedulingIgnoredDuringExecution/nodeSelectorTerms/0/matchExpressions").unwrap().as_array().unwrap().len(),2);
    }
    #[test]
    fn approved_tolerations_preserve_installation_eviction_deadlines() {
        let base: Toleration = serde_json::from_value(json!({"key":"gpu","operator":"Equal","value":"yes","effect":"NoExecute","tolerationSeconds":30})).unwrap();
        let mut extra: Toleration =
            serde_json::from_value(json!({"key":"gpu","operator":"Exists","effect":"NoExecute"}))
                .unwrap();
        assert!(extends_eviction_deadline(&base, &extra));
        extra.toleration_seconds = Some(30);
        assert!(!extends_eviction_deadline(&base, &extra));
        extra.toleration_seconds = None;
        extra.key = Some("other".into());
        assert!(!extends_eviction_deadline(&base, &extra));
    }
    #[test]
    fn template_validates_scope_operators_and_effects() {
        for (rules, path) in [
            (
                json!({"nodeSelector":{"invalid:label":"true"}}),
                "nodeSelector",
            ),
            (
                json!({"tolerations":[{"operator":"Exists","effect":"NoSchedule"}]}),
                "tolerations[0]",
            ),
            (
                json!({"tolerations":[{"key":"gpu","effect":"Invalid"}]}),
                "tolerations[0]",
            ),
            (
                json!({"tolerations":[{"key":"gpu","effect":"NoSchedule","tolerationSeconds":5}]}),
                "tolerations[0]",
            ),
            (
                json!({"affinity":required("Gt",&["high"])}),
                "matchExpressions[0]",
            ),
            (
                json!({"affinity":{"podAffinity":{"requiredDuringSchedulingIgnoredDuringExecution":[{"namespaceSelector":{},"topologyKey":"kubernetes.io/hostname","labelSelector":{}}]}}}),
                "workload namespace",
            ),
            (
                json!({"affinity":{"podAntiAffinity":{"requiredDuringSchedulingIgnoredDuringExecution":[{"topologyKey":"custom/site","labelSelector":{}}]}}}),
                "topologyKey",
            ),
        ] {
            assert!(
                template(rules).validate().unwrap_err().contains(path),
                "{path}"
            );
        }
        assert!(template(json!({"affinity":{"podAffinity":{"preferredDuringSchedulingIgnoredDuringExecution":[{"weight":10,"podAffinityTerm":{"labelSelector":{"matchLabels":{"app":"trainer"}},"topologyKey":"topology.kubernetes.io/zone"}}]}}})).validate().is_ok());
    }
}
