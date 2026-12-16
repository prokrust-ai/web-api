//! Deterministic query deletion inventory for review, admission and cleanup.
//! Callers must list every kind in the query namespace. Names can block deletion,
//! but only a controller pin to an exact object can authorize inclusion.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const KINDS: &[&str] = &[
    "TrainingRun",
    "TrainingStudy",
    "PredictionRun",
    "Model",
    "InferenceEndpoint",
];

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub kind: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Inventory {
    pub children: Vec<Target>,
    pub blockers: Vec<Target>,
    pub active_count: u32,
}

pub fn validate_targets(targets: &[Target]) -> Result<(), String> {
    let mut uids = BTreeSet::new();
    if !(1..=512).contains(&targets.len())
        || targets.iter().any(|t| {
            !matches!(
                t.kind.as_str(),
                "Model" | "TrainingStudy" | "TrainingRun" | "PredictionRun"
            ) || t.name.is_empty()
                || t.uid.is_empty()
                || !uids.insert(&t.uid)
        })
        || targets
            .windows(2)
            .any(|pair| (&pair[0].kind, &pair[0].name) >= (&pair[1].kind, &pair[1].name))
    {
        return Err("Expected 1 to 512 unique, sorted query children with exact UIDs".into());
    }
    Ok(())
}

fn required<'a>(object: &'a Value, field: &str) -> Result<&'a str, String> {
    object[field]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("Missing {field} in deletion inventory"))
}

pub fn managed(meta: &Value) -> bool {
    meta["annotations"]
        .get("argocd.argoproj.io/tracking-id")
        .is_some()
        || meta["annotations"]
            .get("meta.helm.sh/release-name")
            .is_some()
        || meta["labels"]["app.kubernetes.io/managed-by"] == "Helm"
        || meta["labels"].get("argocd.argoproj.io/instance").is_some()
}

// The annotation is written and protected by Operator. The label is for
// indexing only. Never infer ownership from labels, dates or semantic digests.
fn query_pin(object: &Value, kind: &str) -> Result<Option<Value>, String> {
    let meta = &object["metadata"];
    let annotation: Option<Value> = meta["annotations"]
        .get("ml.prokrust.ai/query-ref")
        .map(|text| serde_json::from_str(text.as_str().unwrap_or_default()))
        .transpose()
        .map_err(|_| "Invalid query lineage annotation")?;
    let status_pin = match kind {
        "TrainingStudy" => object.pointer("/status/pinnedInputs/query"),
        "Model" => object.pointer("/status/trainingQueryRef"),
        _ => None,
    }
    .filter(|pin| !pin.is_null());
    let Some(pin) = annotation.as_ref().or(status_pin) else {
        return Ok(None);
    };
    let name = required(pin, "name")?;
    let uid = required(pin, "uid")?;
    let label = meta["labels"].get("ml.prokrust.ai/query-uid");
    if status_pin.is_some_and(|v| v["uid"] != uid || v["name"] != name)
        || (annotation.is_some()
            && (label.is_none()
                || pin["generation"].as_i64().is_none_or(|v| v < 1)
                || !pin["semanticDigest"]
                    .as_str()
                    .and_then(|d| d.strip_prefix("sha256:"))
                    .is_some_and(|hash| {
                        hash.len() == 64
                            && hash
                                .bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    })))
        || label.is_some_and(|v| v != uid)
    {
        return Err("Conflicting query pins in deletion inventory".into());
    }
    Ok(Some(pin.clone()))
}

fn explicit_query<'a>(object: &'a Value, kind: &str) -> Option<&'a str> {
    let spec = &object["spec"];
    match kind {
        "TrainingRun" | "PredictionRun" => spec["queryRef"]["name"].as_str(),
        "TrainingStudy" => spec["template"]["queryRef"]["name"].as_str(),
        _ => None,
    }
}

fn exact(children: &BTreeSet<Target>, kind: &str, reference: &Value) -> bool {
    children.iter().any(|target| {
        target.kind == kind && reference["name"] == target.name && reference["uid"] == target.uid
    })
}

fn consumes(children: &BTreeSet<Target>, object: &Value) -> bool {
    let source = &object["spec"]["modelSource"];
    let binding = &object["status"]["sourceBindings"]["model"];
    let producer = &binding["producer"];
    let resolved = &object["status"]["resolved"]["modelRef"];
    if exact(children, "Model", &binding["output"])
        || exact(children, "Model", resolved)
        || exact(children, "TrainingRun", &binding["trainingRun"])
        || exact(children, "Model", &source["expected"]["output"])
        || exact(
            children,
            producer["kind"].as_str().unwrap_or_default(),
            producer,
        )
    {
        return true;
    }
    // A pending, unbound reference can still resolve to a child after review.
    children.iter().any(|target| {
        source["kind"] == target.kind
            && source["name"] == target.name
            && producer["uid"]
                .as_str()
                .or_else(|| source["expected"]["producerUid"].as_str())
                .is_none_or(|uid| uid == target.uid)
    })
}

pub fn inventory(query: &Value, resources: &[Value]) -> Result<Inventory, String> {
    collect(query, resources, None)
}

pub fn inventory_remaining(
    query: &Value,
    resources: &[Value],
    reviewed: &[Target],
) -> Result<Inventory, String> {
    validate_targets(reviewed)?;
    collect(query, resources, Some(reviewed))
}

fn collect(
    query: &Value,
    resources: &[Value],
    reviewed: Option<&[Target]>,
) -> Result<Inventory, String> {
    let meta = &query["metadata"];
    let namespace = required(meta, "namespace")?;
    let query_name = required(meta, "name")?;
    let query_uid = required(meta, "uid")?;
    let mut objects = BTreeMap::new();
    let mut uids = BTreeSet::new();
    for object in resources {
        let kind = required(object, "kind")?;
        let m = &object["metadata"];
        let name = required(m, "name")?;
        let uid = required(m, "uid")?;
        if !KINDS.contains(&kind)
            || m["namespace"] != namespace
            || !uids.insert(uid)
            || objects.insert((kind, name), object).is_some()
        {
            return Err("Invalid or duplicate object in query namespace inventory".into());
        }
    }
    let mut children = BTreeSet::new();
    let mut blockers = BTreeSet::new();
    let mut unpinned = BTreeSet::new();
    for (&(kind, name), &object) in &objects {
        if kind == "InferenceEndpoint" {
            continue;
        }
        let uid = required(&object["metadata"], "uid")?;
        let target = Target {
            kind: kind.into(),
            name: name.into(),
            uid: uid.into(),
        };
        let intended = explicit_query(object, kind);
        if let Some(pin) = query_pin(object, kind)? {
            if intended.is_some_and(|n| pin["name"] != n)
                || (pin["uid"] == query_uid && pin["name"] != query_name)
            {
                return Err(format!("Conflicting query identity on {kind}/{name}"));
            }
            if pin["uid"] == query_uid {
                children.insert(target);
            }
        } else {
            unpinned.insert(target);
        }
    }

    if children.len() > 512 {
        return Err("Query dependency inventory exceeds the limit of 512 children".into());
    }
    // Legacy trials can be proved by both sides of the Study reservation.
    // During cleanup the reviewed Study can already have been removed.
    for trial in unpinned.iter().filter(|t| t.kind == "TrainingRun") {
        let object = objects[&("TrainingRun", trial.name.as_str())];
        let origin = &object["metadata"]["annotations"];
        let Some(parent) = origin["ml.prokrust.ai/training-study-name"].as_str() else {
            continue;
        };
        let uid = &origin["ml.prokrust.ai/training-study-uid"];
        let pinned = children.iter().any(|study| {
            study.kind == "TrainingStudy"
                && study.name == parent
                && uid == &study.uid
                && objects[&("TrainingStudy", parent)]["status"]["trials"]
                    .as_array()
                    .is_some_and(|trials| {
                        trials.iter().any(|v| {
                            v["trainingRun"]["name"] == trial.name
                                && v["trainingRun"]["uid"] == trial.uid
                        })
                    })
        });
        let retired = reviewed.is_some_and(|list| {
            list.contains(trial)
                && list.iter().any(|t| {
                    t.kind == "TrainingStudy"
                        && t.name == parent
                        && uid == &t.uid
                        && !objects.contains_key(&("TrainingStudy", parent))
                })
        });
        if (pinned || retired) && explicit_query(object, "TrainingRun") == Some(query_name) {
            children.insert(trial.clone());
        }
    }

    for target in &unpinned {
        let object = objects[&(target.kind.as_str(), target.name.as_str())];
        if target.kind == "PredictionRun" && object["spec"]["queryRef"].is_null() {
            let output = &object["status"]["sourceBindings"]["model"]["output"];
            let resolved = &object["status"]["resolved"]["modelRef"];
            if exact(&children, "Model", output) || exact(&children, "Model", resolved) {
                if !output.is_null()
                    && !resolved.is_null()
                    && (output["uid"] != resolved["uid"] || output["name"] != resolved["name"])
                {
                    return Err(format!(
                        "Conflicting model identities on PredictionRun/{}",
                        target.name
                    ));
                }
                children.insert(target.clone());
            }
        }
        if !children.contains(target)
            && (explicit_query(object, &target.kind) == Some(query_name)
                || object["metadata"]["labels"]["ml.prokrust.ai/query-uid"] == query_uid)
        {
            blockers.insert(target.clone());
        }
    }

    if children.len() > 512 {
        return Err("Query dependency inventory exceeds the limit of 512 children".into());
    }
    if let Some(approved) = reviewed {
        for target in approved {
            if let Some(object) = objects.get(&(target.kind.as_str(), target.name.as_str()))
                && (object["metadata"]["uid"] != target.uid || !children.contains(target))
            {
                return Err(format!(
                    "Reviewed {}/{} was replaced or changed lineage",
                    target.kind, target.name
                ));
            }
        }
        if children
            .iter()
            .any(|target| approved.binary_search(target).is_err())
        {
            return Err("Query acquired new children after review".into());
        }
    }

    let mut active_count = 0;
    for (&(kind, name), &object) in &objects {
        let m = &object["metadata"];
        let status = &object["status"];
        let target = Target {
            kind: kind.into(),
            name: name.into(),
            uid: required(m, "uid")?.into(),
        };
        if children.contains(&target) {
            if managed(m)
                || (reviewed.is_none() && !m["deletionTimestamp"].is_null())
                || (kind == "TrainingStudy"
                    && (!status["pendingTrial"].is_null()
                        || !object["spec"]["control"]["deleteChildren"].is_null()))
            {
                blockers.insert(target);
            }
            if matches!(kind, "TrainingRun" | "PredictionRun")
                && (!m["deletionTimestamp"].is_null()
                    || status["observedGeneration"] != m["generation"]
                    || !matches!(
                        status["phase"].as_str(),
                        Some("Succeeded" | "Failed" | "Cancelled")
                    ))
            {
                active_count += 1;
            }
            continue;
        }
        let depends = match kind {
            "InferenceEndpoint" | "PredictionRun" => consumes(&children, object),
            "Model" => exact(&children, "TrainingRun", &object["spec"]["trainingRunRef"]),
            "TrainingStudy" => status["trials"].as_array().is_some_and(|trials| {
                trials.iter().any(|trial| {
                    exact(&children, "TrainingRun", &trial["trainingRun"])
                        || exact(&children, "Model", &trial["modelRef"])
                })
            }),
            "TrainingRun" => children.iter().any(|t| {
                t.kind == "TrainingStudy"
                    && m["annotations"]["ml.prokrust.ai/training-study-uid"] == t.uid
            }),
            _ => false,
        };
        if depends {
            blockers.insert(target);
        }
    }
    Ok(Inventory {
        children: children.into_iter().collect(),
        blockers: blockers.into_iter().collect(),
        active_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resource(kind: &str, name: &str) -> Value {
        json!({"kind":kind,"metadata":{"name":name,"namespace":"work","uid":format!("{name}-uid"),"generation":1}})
    }
    fn query() -> Value {
        resource("PredictionQuery", "query")
    }
    fn pin() -> Value {
        json!({"name":"query","uid":"query-uid","generation":1,"semanticDigest":format!("sha256:{}","a".repeat(64))})
    }
    fn stamped(kind: &str, name: &str) -> Value {
        let mut row = resource(kind, name);
        row["metadata"]["annotations"]["ml.prokrust.ai/query-ref"] = json!(pin().to_string());
        row["metadata"]["labels"]["ml.prokrust.ai/query-uid"] = json!("query-uid");
        row
    }
    fn model() -> Value {
        let mut row = resource("Model", "fit");
        row["status"]["trainingQueryRef"] = pin();
        row
    }
    fn prediction() -> Value {
        let mut row = resource("PredictionRun", "score");
        row["spec"]["modelSource"] = json!({"kind":"Model","name":"fit"});
        row["status"]["sourceBindings"]["model"]["output"] = json!({"name":"fit","uid":"fit-uid"});
        row
    }

    #[test]
    fn scoring_query_controls_membership_and_external_consumers_block() {
        let mut external = prediction();
        external["spec"]["queryRef"] = json!({"name":"other"});
        let mut serving = resource("InferenceEndpoint", "serving");
        serving["spec"]["modelSource"] = json!({"kind":"Model","name":"fit"});
        let rows = [external, serving, model()];
        let review = inventory(&query(), &rows).unwrap();
        assert_eq!(review.children.len(), 1);
        assert_eq!(review.children[0].kind, "Model");
        assert_eq!(review.blockers.len(), 2);
        let mut scoring = stamped("PredictionRun", "explicit");
        scoring["spec"] =
            json!({"modelSource":{"kind":"Model","name":"other"},"queryRef":{"name":"query"}});
        let review = inventory(&query(), &[prediction(), model(), scoring]).unwrap();
        assert!(review.blockers.is_empty());
        assert_eq!(review.children.len(), 3);
        assert_eq!(review.active_count, 2);
        assert!(inventory_remaining(&query(), &[prediction()], &review.children).is_err());
        assert_eq!(
            inventory_remaining(&query(), &[model()], &review.children)
                .unwrap()
                .children
                .len(),
            1
        );
    }

    #[test]
    fn study_proves_exact_trial_and_survives_partial_cleanup() {
        let mut study = resource("TrainingStudy", "study");
        study["status"]["pinnedInputs"]["query"] = pin();
        study["status"]["trials"] = json!([{"trainingRun":{"name":"trial","uid":"trial-uid"}}]);
        let mut trial = resource("TrainingRun", "trial");
        trial["metadata"]["annotations"] = json!({"ml.prokrust.ai/training-study-name":"study","ml.prokrust.ai/training-study-uid":"study-uid"});
        trial["spec"]["queryRef"] = json!({"name":"query"});
        let review = inventory(&query(), &[trial.clone(), study.clone()]).unwrap();
        assert_eq!(review.children.len(), 2);
        assert!(review.blockers.is_empty());
        let remaining =
            inventory_remaining(&query(), std::slice::from_ref(&trial), &review.children).unwrap();
        assert_eq!(remaining.children.len(), 1);
        assert!(remaining.blockers.is_empty());
        for pointer in ["pendingTrial", "deleteChildren"] {
            let mut busy = study.clone();
            if pointer == "pendingTrial" {
                busy["status"][pointer] = json!({});
            } else {
                busy["spec"]["control"][pointer] = json!({});
            }
            assert_eq!(
                inventory(&query(), &[trial.clone(), busy])
                    .unwrap()
                    .blockers[0]
                    .kind,
                "TrainingStudy"
            );
        }
        trial["metadata"]["uid"] = json!("replacement");
        assert_eq!(
            inventory(&query(), &[trial, study]).unwrap().blockers[0].kind,
            "TrainingRun"
        );
    }

    #[test]
    fn names_or_labels_never_authorize_a_child() {
        let mut unbound = resource("TrainingRun", "free");
        unbound["spec"]["queryRef"] = json!({"name":"query"});
        unbound["metadata"]["labels"]["ml.prokrust.ai/query-uid"] = json!("query-uid");
        let unbound_score = json!({"kind":"PredictionRun","metadata":{"name":"score","uid":"score-uid","namespace":"work"},"spec":{"queryRef":{"name":"query"}}});
        let review = inventory(&query(), &[unbound, unbound_score]).unwrap();
        assert_eq!(review.blockers.len(), 2);
        assert!(review.children.is_empty());
        let mut replacement = query();
        replacement["metadata"]["uid"] = json!("replacement");
        assert!(
            inventory(&replacement, &[model(), stamped("TrainingRun", "train")])
                .unwrap()
                .children
                .is_empty()
        );
        let mut mismatch = stamped("TrainingRun", "train");
        mismatch["metadata"]["labels"]["ml.prokrust.ai/query-uid"] = json!("unrelated");
        assert!(inventory(&query(), &[mismatch]).is_err());
    }

    #[test]
    fn no_new_uids_or_replacements_can_join_an_accepted_request() {
        let children = inventory(&query(), &[model()]).unwrap().children;
        let mut replacement = resource("Model", "fit");
        replacement["metadata"]["uid"] = json!("replacement");
        assert!(inventory_remaining(&query(), &[replacement], &children).is_err());
        assert!(inventory_remaining(&query(), &[model(), prediction()], &children).is_err());
        let mut managed = model();
        managed["metadata"]["annotations"]["argocd.argoproj.io/tracking-id"] = json!("managed");
        assert_eq!(
            inventory_remaining(&query(), &[managed], &children)
                .unwrap()
                .blockers,
            children
        );
        let mut deleting = model();
        deleting["metadata"]["deletionTimestamp"] = json!("2026-10-23T01:00:00Z");
        assert_eq!(
            inventory(&query(), std::slice::from_ref(&deleting))
                .unwrap()
                .blockers,
            children
        );
        assert!(
            inventory_remaining(&query(), &[deleting], &children)
                .unwrap()
                .blockers
                .is_empty()
        );
        assert!(
            inventory_remaining(&query(), &[], &children)
                .unwrap()
                .children
                .is_empty()
        );
        assert!(validate_targets(&[children[0].clone(), children[0].clone()]).is_err());
    }
}
