//! Bounded caller-scoped read projection. No activity request starts work.
use crate::{
    kubernetes::{Kind, api, check_uid, kube_error, validate_identity},
    proto::prokrust::api::v1alpha1::*,
};
use connectrpc::{ConnectError, ErrorCode};
use kube::{
    Api, Client,
    api::ListParams,
    core::{ApiResource, DynamicObject, GroupVersionKind},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const KINDS: &[(&str, Kind)] = &[
    ("SnapshotPreparation", Kind::SnapshotPreparation),
    ("TableSnapshot", Kind::TableSnapshot),
    ("GraphSnapshot", Kind::GraphSnapshot),
    ("SnapshotBuild", Kind::SnapshotBuild),
    ("TrainingStudy", Kind::TrainingStudy),
    ("TrainingRun", Kind::TrainingRun),
    ("PredictionRun", Kind::PredictionRun),
    ("InferenceEndpoint", Kind::InferenceEndpoint),
    ("Model", Kind::Model),
    ("Graph", Kind::Graph),
    ("Table", Kind::Table),
    ("PredictionQuery", Kind::PredictionQuery),
];
fn err(code: ErrorCode, message: &str) -> ConnectError {
    ConnectError::new(code, message)
}
fn kind(name: &str) -> Result<Kind, ConnectError> {
    KINDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, k)| *k)
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "Unsupported activity kind"))
}
fn string(value: &Value, path: &str) -> String {
    value
        .pointer(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .into()
}
fn reference(namespace: &str, kind: &str, name: &str, uid: &str) -> ActivityReference {
    ActivityReference {
        namespace: namespace.into(),
        kind: kind.into(),
        name: name.into(),
        uid: uid.into(),
        ..Default::default()
    }
}
fn id(r: &ActivityReference) -> String {
    format!("{}/{}/{}/{}", r.namespace, r.kind, r.name, r.uid)
}
fn structured_failure(value: &Value) -> Option<Value> {
    let mut failure = json!({
        "code": value["code"].as_str()?,
        "stage": value["stage"].as_str()?,
        "message": value["message"].as_str()?,
        "suggestedAction": value["suggestedAction"].as_str()?,
        "retryable": value["retryable"].as_bool()?,
        "at": value["at"].as_str()?,
    });
    let related = &value["relatedResource"];
    if let (Some(api_version), Some(kind), Some(name), Some(uid)) = (
        related["apiVersion"].as_str(),
        related["kind"].as_str(),
        related["name"].as_str(),
        related["uid"].as_str(),
    ) {
        failure["relatedResource"] =
            json!({"apiVersion":api_version,"kind":kind,"name":name,"uid":uid});
    }
    Some(failure)
}

fn activity_group(state: &str) -> u8 {
    match state {
        "Pending"
        | "Reconciling"
        | "Validating"
        | "Freezing"
        | "WaitingForProducerCapacity"
        | "Queued"
        | "Running"
        | "Verifying"
        | "Committing"
        | "Cancelling"
        | "Deleting"
        | "Planned"
        | "Retrying"
        | "Awaiting publication"
        | "Admitted"
        | "Candidate"
        | "Preparing"
        | "Provisioning"
        | "Probing"
        | "Updating"
        | "WaitingForDependencies"
        | "Resolving"
        | "PreparingTables"
        | "PreparingGraph" => 0,
        "Ready" | "Succeeded" | "Completed" | "Cancelled" | "Skipped" => 2,
        _ => 1,
    }
}

fn project(kind: &str, object: &DynamicObject) -> Result<ActivityNode, ConnectError> {
    let namespace = object
        .metadata
        .namespace
        .as_deref()
        .ok_or_else(|| err(ErrorCode::DataLoss, "Missing activity namespace"))?;
    let uid = object
        .metadata
        .uid
        .as_deref()
        .ok_or_else(|| err(ErrorCode::DataLoss, "Missing activity UID"))?;
    let r = reference(
        namespace,
        kind,
        object.metadata.name.as_deref().unwrap_or_default(),
        uid,
    );
    let status = &object.data["status"];
    let current = status["observedGeneration"].as_i64() == object.metadata.generation;
    let phase = string(status, "/phase");
    let ready = current
        && status["conditions"].as_array().is_some_and(|v| {
            v.iter().any(|c| {
                c["type"] == "Ready"
                    && c["status"] == "True"
                    && c["observedGeneration"].as_i64() == object.metadata.generation
            })
        });
    let reason = status["conditions"].as_array().and_then(|v| {
        v.iter().find(|c| {
            c["status"] == "False" && c["observedGeneration"].as_i64() == object.metadata.generation
        })
    });
    let structured = current
        .then(|| structured_failure(&status["failure"]))
        .flatten();
    let execution = matches!(
        kind,
        "TrainingRun" | "PredictionRun" | "TrainingStudy" | "SnapshotBuild"
    );
    let failed = current && (phase == "Failed" || (!execution && status["failure"].is_object()));
    let display = if !current {
        "Reconciling"
    } else if failed {
        "Failed"
    } else if ready {
        "Ready"
    } else if phase == "Succeeded" && matches!(kind, "TableSnapshot" | "GraphSnapshot") {
        "Awaiting publication"
    } else if phase.is_empty() {
        "Pending"
    } else {
        &phase
    };
    let deleting = object.metadata.deletion_timestamp.is_some();
    let display = if deleting { "Deleting" } else { display };
    let diagnostic = status["failure"]["code"]
        .as_str()
        .or_else(|| status["diagnosticCode"].as_str())
        .or_else(|| reason.and_then(|c| c["reason"].as_str()))
        .unwrap_or_default();
    let mut message = if execution && current && status["failure"].is_object() {
        structured
            .as_ref()
            .and_then(|failure| failure["message"].as_str())
            .unwrap_or("A structured execution diagnostic is unavailable.")
            .into()
    } else if current {
        status["failure"]["message"]
            .as_str()
            .or_else(|| reason.and_then(|c| c["message"].as_str()))
            .unwrap_or_default()
            .to_string()
    } else {
        "Status has not observed the latest generation".into()
    };
    let mut stage = string(status, "/progress/stage");
    let mut progress = status
        .get("progress")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(json!({}));
    if current
        && let Some(retryable) = status
            .pointer("/failure/retryable")
            .and_then(Value::as_bool)
    {
        progress["reportedRetryable"] = json!(retryable);
    }
    if let Some(failure) = structured {
        stage = failure["stage"].as_str().unwrap_or_default().into();
        progress["failure"] = failure;
    }
    if current && let Some(history) = status["failureHistory"].as_array() {
        let start = history.len().saturating_sub(20);
        let history: Vec<_> = history[start..]
            .iter()
            .filter_map(structured_failure)
            .collect();
        if !history.is_empty() {
            progress["failureHistory"] = json!(history);
        }
    }
    if current && kind == "SnapshotPreparation" {
        let planned = object
            .data
            .pointer("/spec/tables")
            .and_then(Value::as_object);
        let total = planned.map_or(0, |v| v.len());
        let count = |phase: &str| {
            planned.map_or(0, |tables| {
                tables
                    .keys()
                    .filter(|alias| status["tables"][*alias]["phase"] == phase)
                    .count()
            })
        };
        let ready = count("Ready");
        let failed = count("Failed");
        let summary = format!(
            "{ready} / {total} table snapshots ready{}",
            if failed > 0 {
                format!(" · {failed} failed")
            } else {
                String::new()
            }
        );
        message = if message.is_empty() {
            summary
        } else {
            format!("{summary}. {message}")
        };
        stage = match phase.as_str() {
            "NeedsReview" => "Review required",
            "Blocked" => "Waiting for input evidence",
            "Ready" => "Published and verified",
            _ if ready < total => "Preparing table snapshots",
            _ if status["graphSnapshot"]["phase"] == "Failed" => "Graph build failed",
            _ => "Graph materialization",
        }
        .into();
        progress["tablesReady"] = json!(ready);
        progress["tablesTotal"] = json!(total);
        progress["tablesFailed"] = json!(failed);
        if let Some(pin) = status.get("pinDiagnostic").filter(|v| v.is_object()) {
            let observed = pin["observed"].as_str().unwrap_or("evidence unavailable");
            message.push_str(&format!(
                ". {}/{} {}: expected {}; observed {}",
                pin["kind"].as_str().unwrap_or("Resource"),
                pin["name"].as_str().unwrap_or("unknown"),
                pin["field"].as_str().unwrap_or("pin"),
                pin["expected"].as_str().unwrap_or("unknown"),
                observed
            ));
        }
    }
    if deleting {
        stage = "Cleanup and deletion".into();
        message = "Deletion accepted; waiting for controller cleanup and Kubernetes removal".into();
        let last = if execution {
            progress.pointer("/failure/message").and_then(Value::as_str)
        } else {
            status["failure"]["message"]
                .as_str()
                .or_else(|| reason.and_then(|c| c["message"].as_str()))
        };
        if let Some(last) = last {
            message.push_str(&format!(
                ". Last recorded diagnostic{}: {last}",
                if current {
                    ""
                } else {
                    " (previous generation)"
                }
            ));
        }
    }
    let context = match kind {
        "SnapshotPreparation" => string(&object.data, "/spec/graphRef/name"),
        "GraphSnapshot" => string(&object.data, "/spec/data/graphRef/name"),
        "TableSnapshot" => string(&object.data, "/spec/data/tableRef/name"),
        "SnapshotBuild" => object
            .data
            .pointer("/spec/request/ordinal")
            .and_then(Value::as_u64)
            .map(|ordinal| format!("Build attempt {ordinal}"))
            .unwrap_or_else(|| "Snapshot build".into()),
        _ => String::new(),
    };
    let display_name = if context.is_empty() {
        object.metadata.name.clone().unwrap_or_default()
    } else {
        context
    };
    let node = json!({
        "id":id(&r), "resourceRef":r, "resourceVersion":object.metadata.resource_version.clone().unwrap_or_default(),
        "observedGeneration":status["observedGeneration"].as_i64().unwrap_or_default().to_string(),
        "phase":phase, "displayState":display, "reasonCode":if current || deleting {diagnostic}else{""},
        "message":message, "stage":stage, "startedAt":string(status,"/startedAt"), "finishedAt":string(status,"/finishedAt"),
        "progress":progress, "published":!deleting && ready && (status["publication"].is_object() || status["outputs"]["graphSnapshot"].is_object() || status["outputs"]["model"].is_object()),
        "displayName":display_name, "createdAt": object.metadata.creation_timestamp.as_ref().map(|v| v.0.to_string()).unwrap_or_default()
    });
    serde_json::from_value(node).map_err(|_| err(ErrorCode::DataLoss, "Activity projection failed"))
}
async fn inventory(
    client: Client,
    namespace: &str,
) -> Result<(BTreeMap<String, (String, DynamicObject)>, Vec<ActivityNode>), ConnectError> {
    let mut objects = BTreeMap::new();
    let mut unavailable = Vec::new();
    let mut bytes = 0usize;
    for (name, k) in KINDS {
        if matches!(*name, "Graph" | "Table" | "PredictionQuery" | "Model") {
            continue;
        }
        let resources = api(client.clone(), namespace, *k);
        let mut token: Option<String> = None;
        loop {
            let mut params = ListParams::default().limit(100);
            if let Some(t) = &token {
                params = params.continue_token(t);
            }
            let page = match resources.list(&params).await {
                Ok(v) => v,
                Err(kube::Error::Api(e)) if e.code == 403 => {
                    unavailable.push(ActivityNode {
                        id: format!("unavailable/{name}"),
                        unavailable_reason: "Forbidden".into(),
                        message: format!("Cannot list {name} activities with current permissions"),
                        ..Default::default()
                    });
                    break;
                }
                Err(e) => return Err(kube_error(e)),
            };
            for object in page.items {
                bytes += serde_json::to_vec(&object)
                    .map_err(|_| err(ErrorCode::DataLoss, "Invalid activity"))?
                    .len();
                if objects.len() >= 5000 || bytes > 16 * 1024 * 1024 {
                    return Err(err(
                        ErrorCode::ResourceExhausted,
                        "Activity inventory exceeds namespace metadata budget",
                    ));
                }
                let node = project(name, &object)?;
                objects.insert(node.id, ((*name).into(), object));
            }
            token = page.metadata.continue_.filter(|v| !v.is_empty());
            if token.is_none() {
                break;
            }
        }
    }
    Ok((objects, unavailable))
}
fn page<T: serde::Serialize>(
    rows: Vec<T>,
    size: i32,
    token: &str,
    scope: &Value,
) -> Result<(Vec<T>, String), ConnectError> {
    if !(0..=200).contains(&size) || token.len() > 2048 {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Activity page size must be 0..200 and cursor bounded",
        ));
    }
    let signature = prokrust_contracts::canonical_sha256(&json!({"scope":scope,"rows":rows}))
        .map_err(|_| err(ErrorCode::Internal, "Activity cursor failed"))?;
    let offset = if token.is_empty() {
        0
    } else {
        let cursor: Value = serde_json::from_str(token)
            .map_err(|_| err(ErrorCode::InvalidArgument, "Invalid activity cursor"))?;
        if cursor["revision"] != signature {
            return Err(err(
                ErrorCode::OutOfRange,
                "Activity changed; restart listing",
            ));
        }
        cursor["offset"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| err(ErrorCode::InvalidArgument, "Invalid activity offset"))?
    };
    if offset > rows.len() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Activity offset out of bounds",
        ));
    }
    let count = if size == 0 { 50 } else { size as usize };
    let next = if offset + count < rows.len() {
        json!({"revision":signature,"offset":offset+count}).to_string()
    } else {
        String::new()
    };
    Ok((rows.into_iter().skip(offset).take(count).collect(), next))
}
async fn list_inner(
    client: Client,
    req: ListActivitiesRequest,
) -> Result<ListActivitiesResponse, ConnectError> {
    validate_identity(&req.namespace, "default")?;
    for requested in &req.kinds {
        kind(requested)?;
    }
    let (objects, unavailable) = inventory(client, &req.namespace).await?;
    let mut children = BTreeSet::new();
    for (_, object) in objects.values() {
        for pointer in ["/status/tables", "/status/graphSnapshot"] {
            let steps = object.data.pointer(pointer).into_iter().flat_map(|v| {
                if pointer.ends_with("tables") {
                    v.as_object()
                        .map(|m| m.values().collect::<Vec<_>>())
                        .unwrap_or_default()
                } else {
                    vec![v]
                }
            });
            for step in steps {
                if step["reused"] != true
                    && let Some(uid) = step["snapshotRef"]["uid"].as_str()
                {
                    children.insert(uid.to_owned());
                }
            }
        }
        if let Some(trials) = object
            .data
            .pointer("/status/trials")
            .and_then(Value::as_array)
        {
            for trial in trials {
                if let Some(uid) = trial.pointer("/trainingRun/uid").and_then(Value::as_str) {
                    children.insert(uid.into());
                }
            }
        }
    }
    let mut roots = Vec::new();
    for (name, object) in objects.values() {
        if matches!(
            name.as_str(),
            "SnapshotBuild" | "Graph" | "Table" | "PredictionQuery" | "Model"
        ) || children.contains(object.metadata.uid.as_deref().unwrap_or_default())
            || (!req.kinds.is_empty() && !req.kinds.contains(name))
        {
            continue;
        }
        let node = project(name, object)?;
        if req.states.is_empty() || req.states.contains(&node.display_state) {
            roots.push(node);
        }
    }
    roots.extend(unavailable);
    roots.sort_by(|a, b| {
        (activity_group(&a.display_state), &a.id).cmp(&(activity_group(&b.display_state), &b.id))
    });
    let revision = prokrust_contracts::canonical_sha256(&json!(roots))
        .map_err(|_| err(ErrorCode::Internal, "Activity revision failed"))?;
    let (roots, next_page_token) = page(
        roots,
        req.page_size,
        &req.page_token,
        &json!({"namespace":req.namespace,"kinds":req.kinds,"states":req.states}),
    )?;
    Ok(ListActivitiesResponse {
        roots,
        next_page_token,
        revision,
        ..Default::default()
    })
}
async fn read(client: Client, r: &ActivityReference) -> Result<DynamicObject, ConnectError> {
    validate_identity(&r.namespace, &r.name)?;
    let object = api(client.clone(), &r.namespace, kind(&r.kind)?)
        .get(&r.name)
        .await
        .map_err(kube_error)?;
    if !r.uid.is_empty() {
        check_uid(&object, &r.uid)?;
    }
    if r.kind == "SnapshotBuild" {
        crate::snapshot_build::authorize_target(client, &r.namespace, &object).await?;
    }
    Ok(object)
}
fn linked(namespace: &str, kind: &str, value: &Value) -> Option<ActivityReference> {
    Some(reference(
        namespace,
        kind,
        value["name"].as_str()?,
        value["uid"]
            .as_str()
            .or_else(|| {
                value
                    .pointer("/expected/producerUid")
                    .and_then(Value::as_str)
            })
            .or_else(|| value.pointer("/expected/uid").and_then(Value::as_str))
            .unwrap_or_default(),
    ))
}
fn links(
    kind: &str,
    object: &DynamicObject,
) -> Vec<(String, Option<ActivityReference>, i32, String)> {
    let ns = object.metadata.namespace.as_deref().unwrap_or_default();
    let mut out = Vec::new();
    let spec = &object.data["spec"];
    let input = if kind == "TrainingStudy" {
        &spec["template"]
    } else {
        spec
    };
    for (key, binding_key, output_kind) in [
        ("graphSnapshotSource", "graphSnapshot", "GraphSnapshot"),
        ("modelSource", "model", "Model"),
    ] {
        let source = &input[key];
        if let Some(source_kind) = source["kind"].as_str()
            && matches!(
                source_kind,
                "SnapshotPreparation" | "GraphSnapshot" | "Model" | "TrainingRun" | "TrainingStudy"
            )
        {
            let binding = &object.data["status"]["sourceBindings"][binding_key];
            let producer = &binding["producer"];
            let declared = if producer["kind"] == source["kind"]
                && producer["name"] == source["name"]
                && producer["uid"].as_str().is_some_and(|uid| !uid.is_empty())
            {
                producer
            } else {
                source
            };
            out.push((
                key.into(),
                linked(ns, source_kind, declared),
                2,
                "WaitingForDependencies".into(),
            ));
            if let Some(reference) = linked(ns, output_kind, &binding["output"]) {
                out.push((
                    format!("Resolved {binding_key}"),
                    Some(reference),
                    2,
                    "Ready".into(),
                ));
            }
        }
    }
    for (key, target_kind) in [("queryRef", "PredictionQuery"), ("graphRef", "Graph")] {
        if let Some(reference) = linked(ns, target_kind, &input[key]) {
            out.push((
                key.into(),
                Some(reference),
                2,
                "WaitingForDependencies".into(),
            ));
        }
    }
    if let Some(model) = linked(ns, "Model", &object.data["status"]["outputs"]["model"]) {
        out.push(("Published model".into(), Some(model), 1, "Ready".into()));
    }
    match kind {
        "SnapshotPreparation" => {
            let tables = object
                .data
                .pointer("/spec/tables")
                .and_then(Value::as_object);
            if let Some(tables) = tables {
                for alias in tables.keys() {
                    let step = &object.data["status"]["tables"][alias];
                    out.push((
                        alias.clone(),
                        linked(ns, "TableSnapshot", &step["snapshotRef"])
                            .or_else(|| linked(ns, "TableSnapshot", &tables[alias]["snapshotRef"])),
                        if step["reused"] == true || tables[alias]["snapshotRef"].is_object() {
                            3
                        } else {
                            2
                        },
                        string(step, "/phase"),
                    ));
                }
            }
            let step = &object.data["status"]["graphSnapshot"];
            out.push((
                "$graph".into(),
                linked(ns, "GraphSnapshot", &step["snapshotRef"]),
                2,
                string(step, "/phase"),
            ));
        }
        "Graph" => {
            if let Some(tables) = spec["tables"].as_object() {
                for (alias, table) in tables {
                    out.push((
                        alias.clone(),
                        linked(ns, "Table", &table["tableRef"]),
                        2,
                        "WaitingForDependencies".into(),
                    ));
                }
            }
        }
        "TableSnapshot" | "GraphSnapshot" => {
            for key in ["activeBuildRef", "lastBuildRef"] {
                if let Some(r) = linked(ns, "SnapshotBuild", &object.data["status"][key]) {
                    out.push((key.into(), Some(r), 1, String::new()));
                }
            }
            if kind == "GraphSnapshot"
                && let Some(inputs) = object
                    .data
                    .pointer("/spec/data/tableSnapshots")
                    .and_then(Value::as_object)
            {
                for (alias, input) in inputs {
                    out.push((
                        alias.clone(),
                        linked(ns, "TableSnapshot", input),
                        2,
                        String::new(),
                    ));
                }
            }
        }
        "TrainingStudy" => {
            let trials = object
                .data
                .pointer("/status/trials")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let planned = object
                .data
                .pointer("/status/plannedTrials")
                .and_then(Value::as_array)
                .unwrap_or(&trials);
            for plan in planned {
                let index = plan["candidateIndex"].as_u64().unwrap_or_default();
                let seed = plan["seed"].as_str().unwrap_or_default();
                let trial = trials.iter().find(|trial| {
                    trial["candidateIndex"] == plan["candidateIndex"]
                        && trial["seed"] == plan["seed"]
                });
                out.push((
                    format!("candidate-{index}/seed-{seed}"),
                    trial.and_then(|trial| linked(ns, "TrainingRun", &trial["trainingRun"])),
                    1,
                    trial
                        .map(|trial| string(trial, "/phase"))
                        .unwrap_or_else(|| "Planned".into()),
                ));
            }
        }
        _ => {}
    }
    out
}
async fn get_inner(
    client: Client,
    req: GetActivityRequest,
) -> Result<GetActivityResponse, ConnectError> {
    let r = req
        .root_ref
        .as_option()
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "Root identity required"))?;
    if r.uid.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Root activity UID required",
        ));
    }
    let root = read(client.clone(), r).await?;
    let root_node = project(&r.kind, &root)?;
    let mut nodes = BTreeMap::from([(root_node.id.clone(), root_node)]);
    let mut edges = Vec::new();
    let mut queue = vec![(r.kind.clone(), root)];
    let mut incomplete = false;
    while let Some((name, object)) = queue.pop() {
        let parent = project(&name, &object)?.id;
        let mut children = links(&name, &object);
        if matches!(name.as_str(), "TableSnapshot" | "GraphSnapshot") {
            let builds = api(client.clone(), &r.namespace, Kind::SnapshotBuild);
            let mut continuation: Option<String> = None;
            let mut inspected = 0usize;
            loop {
                let mut params = ListParams::default().limit(100);
                if let Some(token) = &continuation {
                    params = params.continue_token(token);
                }
                let page = match builds.list(&params).await {
                    Ok(page) => page,
                    Err(kube::Error::Api(e)) if e.code == 403 => {
                        let child = format!("{parent}/build-history-unavailable");
                        nodes.insert(
                            child.clone(),
                            ActivityNode {
                                id: child.clone(),
                                unavailable_reason: "Forbidden".into(),
                                message: "Build history is not readable".into(),
                                ..Default::default()
                            },
                        );
                        edges.push(ActivityEdge {
                            from: parent.clone(),
                            to: child,
                            kind: 1.into(),
                            ..Default::default()
                        });
                        break;
                    }
                    Err(e) => return Err(kube_error(e)),
                };
                inspected += page.items.len();
                if inspected > 5000 {
                    incomplete = true;
                    break;
                }
                for build in page.items {
                    if build
                        .data
                        .pointer("/spec/request/snapshotRef/uid")
                        .and_then(Value::as_str)
                        == object.metadata.uid.as_deref()
                    {
                        let reference = reference(
                            &r.namespace,
                            "SnapshotBuild",
                            build.metadata.name.as_deref().unwrap_or_default(),
                            build.metadata.uid.as_deref().unwrap_or_default(),
                        );
                        children.push(("build".into(), Some(reference), 1, String::new()));
                    }
                }
                continuation = page.metadata.continue_.filter(|v| !v.is_empty());
                if continuation.is_none() {
                    break;
                }
            }
        }
        for (step, reference, relation, phase) in children {
            if nodes.len() >= 1000 {
                incomplete = true;
                break;
            }
            let (child, node, loaded) = if let Some(r) = reference {
                let child = id(&r);
                if nodes.contains_key(&child) {
                    edges.push(ActivityEdge {
                        from: parent.clone(),
                        to: child,
                        kind: relation.into(),
                        label: step.clone(),
                        ..Default::default()
                    });
                    continue;
                }
                match read(client.clone(), &r).await {
                    Ok(v) => {
                        let node = project(&r.kind, &v)?;
                        let loaded = if nodes.contains_key(&node.id) {
                            None
                        } else {
                            Some((r.kind, v))
                        };
                        (node.id.clone(), node, loaded)
                    }
                    Err(e) => {
                        let unavailable = match e.code {
                            ErrorCode::PermissionDenied => "Forbidden",
                            ErrorCode::NotFound => {
                                if r.uid.is_empty() {
                                    "Missing"
                                } else {
                                    "Deleted"
                                }
                            }
                            ErrorCode::FailedPrecondition => "Replaced",
                            _ => return Err(e),
                        };
                        (
                            child.clone(),
                            ActivityNode {
                                id: child,
                                resource_ref: Some(r.clone()).into(),
                                unavailable_reason: unavailable.into(),
                                display_name: format!("{}/{}", r.kind, r.name),
                                display_state: if unavailable == "Missing" {
                                    "WaitingForDependencies".into()
                                } else {
                                    unavailable.into()
                                },
                                message: format!("{}/{}: {unavailable}", r.kind, r.name),
                                ..Default::default()
                            },
                            None,
                        )
                    }
                }
            } else {
                let child = format!("{parent}/planned/{step}");
                (
                    child.clone(),
                    ActivityNode {
                        id: child,
                        phase: phase.clone(),
                        display_state: if phase.is_empty() {
                            "Waiting for dependencies".into()
                        } else {
                            phase
                        },
                        display_name: if step == "$graph" {
                            "Graph materialization".into()
                        } else {
                            step.clone()
                        },
                        message: format!("Planned {step}"),
                        ..Default::default()
                    },
                    None,
                )
            };
            edges.push(ActivityEdge {
                from: parent.clone(),
                to: child.clone(),
                kind: relation.into(),
                label: step.clone(),
                ..Default::default()
            });
            nodes.insert(child, node);
            if let Some(v) = loaded {
                queue.push(v);
            }
        }
    }
    let (nodes, next_page_token) = page(
        nodes.into_values().collect(),
        req.page_size,
        &req.page_token,
        &serde_json::to_value(r).unwrap_or_default(),
    )?;
    let visible: BTreeSet<_> = nodes.iter().map(|n| n.id.as_str()).collect();
    edges.retain(|e| visible.contains(e.to.as_str()));
    edges.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
    edges.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.kind == b.kind);
    Ok(GetActivityResponse {
        nodes,
        edges,
        next_page_token,
        incomplete,
        ..Default::default()
    })
}
fn argo_url(base: &str, namespace: &str, workflow: &str) -> Option<String> {
    validate_identity(namespace, workflow).ok()?;
    let uri: axum::http::Uri = base.parse().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.host().is_none()
        || uri.query().is_some()
        || base.contains('#')
        || uri.authority()?.as_str().contains('@')
    {
        return None;
    }
    Some(format!(
        "{}/workflows/{}/{}",
        base.trim_end_matches('/'),
        namespace,
        workflow
    ))
}

async fn execution_inner(
    client: Client,
    req: GetActivityExecutionRequest,
) -> Result<GetActivityExecutionResponse, ConnectError> {
    let owner = req
        .owner_ref
        .as_option()
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "Owner identity required"))?;
    let object = read(client.clone(), owner).await?;
    if !matches!(
        owner.kind.as_str(),
        "SnapshotBuild" | "TrainingRun" | "PredictionRun"
    ) {
        return Err(err(
            ErrorCode::InvalidArgument,
            "Execution requires a build or run",
        ));
    }
    let Some(r) = linked(
        &owner.namespace,
        "Workflow",
        &object.data["status"]["workflowRef"],
    ) else {
        return Ok(GetActivityExecutionResponse {
            unavailable_reason: "WorkflowUnavailable".into(),
            ..Default::default()
        });
    };
    if let Some(expected) = req.workflow_ref.as_option()
        && expected != &r
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Workflow identity changed",
        ));
    }
    let api_resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("argoproj.io", "v1alpha1", "Workflow"),
        "workflows",
    );
    let workflows: Api<DynamicObject> =
        Api::namespaced_with(client, &owner.namespace, &api_resource);
    let workflow = match workflows.get(&r.name).await {
        Ok(v) => v,
        Err(kube::Error::Api(e)) if e.code == 404 || e.code == 403 => {
            return Ok(GetActivityExecutionResponse {
                unavailable_reason: if e.code == 403 {
                    "Forbidden"
                } else {
                    "WorkflowUnavailable"
                }
                .into(),
                ..Default::default()
            });
        }
        Err(e) => return Err(kube_error(e)),
    };
    check_uid(&workflow, &r.uid)?;
    if workflow
        .metadata
        .annotations
        .as_ref()
        .and_then(|m| m.get("ml.prokrust.ai/owner-uid"))
        != Some(&owner.uid)
        || !workflow
            .metadata
            .owner_references
            .as_ref()
            .is_some_and(|refs| {
                refs.iter().any(|r| {
                    r.uid == owner.uid && r.kind == owner.kind && r.controller == Some(true)
                })
            })
    {
        return Err(err(
            ErrorCode::FailedPrecondition,
            "Workflow owner chain changed",
        ));
    }
    let status = &object.data["status"];
    let diagnostic = (status["observedGeneration"].as_i64() == object.metadata.generation)
        .then(|| structured_failure(&status["failure"]))
        .flatten();
    let nodes = workflow_nodes(&workflow, &r)?;
    let (nodes, next_page_token) = page(
        nodes,
        req.page_size,
        &req.page_token,
        &serde_json::to_value(&r).unwrap_or_default(),
    )?;
    Ok(GetActivityExecutionResponse {
        nodes,
        next_page_token,
        workflow_ref: Some(r.clone()).into(),
        phase: string(&workflow.data, "/status/phase"),
        message: diagnostic
            .as_ref()
            .and_then(|failure| failure["message"].as_str())
            .unwrap_or_else(|| safe_workflow_message(&workflow.data["status"]))
            .into(),
        ui_url: std::env::var("PROKRUST_ARGO_UI_BASE_URL")
            .ok()
            .and_then(|base| argo_url(&base, &r.namespace, &r.name))
            .unwrap_or_default(),
        ..Default::default()
    })
}

pub(crate) async fn list(
    client: Client,
    req: ListActivitiesRequest,
) -> Result<ListActivitiesResponse, ConnectError> {
    tokio::time::timeout(std::time::Duration::from_secs(20), list_inner(client, req))
        .await
        .map_err(|_| {
            err(
                ErrorCode::DeadlineExceeded,
                "Activity metadata deadline exceeded",
            )
        })?
}

pub(crate) async fn get(
    client: Client,
    req: GetActivityRequest,
) -> Result<GetActivityResponse, ConnectError> {
    tokio::time::timeout(std::time::Duration::from_secs(20), get_inner(client, req))
        .await
        .map_err(|_| {
            err(
                ErrorCode::DeadlineExceeded,
                "Activity metadata deadline exceeded",
            )
        })?
}

fn safe_workflow_message(node: &Value) -> &'static str {
    match node["phase"].as_str() {
        Some("Error" | "Failed") => "Execution failed without an available structured cause.",
        _ => "",
    }
}

fn workflow_nodes(
    workflow: &DynamicObject,
    r: &ActivityReference,
) -> Result<Vec<ActivityNode>, ConnectError> {
    let mut nodes = Vec::new();
    if let Some(status) = workflow
        .data
        .pointer("/status/nodes")
        .and_then(Value::as_object)
    {
        if status.len() > 5000 {
            return Err(err(
                ErrorCode::ResourceExhausted,
                "Workflow node inventory exceeds limit",
            ));
        }
        let mut attempts = BTreeMap::new();
        for (parent, retry) in status.iter().filter(|(_, v)| v["type"] == "Retry") {
            if let Some(children) = retry["children"].as_array() {
                for (index, child) in children.iter().enumerate() {
                    if let Some(child) = child.as_str() {
                        let later_attempt_observed = children[index + 1..].iter().any(|next| {
                            next.as_str().is_some_and(|next| status.contains_key(next))
                        });
                        // Ambiguous membership cannot be used to classify a retry.
                        attempts
                            .entry(child)
                            .and_modify(|attempt| *attempt = None)
                            .or_insert(Some((parent, retry, index + 1, later_attempt_observed)));
                    }
                }
            }
        }
        for (key, v) in status {
            let mut progress = json!({"nodeType":string(v,"/type"),"templateName":string(v,"/templateName"),"safeMessage":true});
            if v["type"] == "Retry" {
                progress["attemptChildren"] = json!(v["children"].as_array().map_or(0, Vec::len));
            }
            if let Some(Some((parent, retry, attempt, later_attempt_observed))) =
                attempts.get(key.as_str())
            {
                progress["attempt"] = json!(attempt);
                progress["retryParentId"] = json!(format!("{}/{parent}", id(r)));
                if matches!(v["phase"].as_str(), Some("Failed" | "Error")) {
                    let state = match retry["phase"].as_str() {
                        Some("Succeeded") => Some("Recovered"),
                        _ if *later_attempt_observed => Some("Superseded"),
                        Some("Running") => Some("Retrying"),
                        Some("Error" | "Failed") => Some("Unresolved"),
                        _ => None,
                    };
                    if let Some(state) = state {
                        progress["retryState"] = json!(state);
                    }
                }
            }
            if let Some(exit) = v
                .pointer("/outputs/exitCode")
                .filter(|v| v.is_string() || v.is_number())
            {
                progress["exitCode"] = exit.clone();
            }
            nodes.push(ActivityNode {
                id: format!("{}/{key}", id(r)),
                phase: string(v, "/phase"),
                display_state: if string(v, "/phase").is_empty() {
                    "Not started".into()
                } else {
                    string(v, "/phase")
                },
                stage: string(v, "/displayName"),
                message: safe_workflow_message(v).into(),
                progress: Some(serde_json::from_value(progress).map_err(|_| {
                    err(ErrorCode::DataLoss, "Workflow metadata projection failed")
                })?)
                .into(),
                started_at: string(v, "/startedAt"),
                finished_at: string(v, "/finishedAt"),
                ..Default::default()
            });
        }
    }
    Ok(nodes)
}

pub(crate) async fn execution(
    client: Client,
    req: GetActivityExecutionRequest,
) -> Result<GetActivityExecutionResponse, ConnectError> {
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        execution_inner(client, req),
    )
    .await
    .map_err(|_| {
        err(
            ErrorCode::DeadlineExceeded,
            "Activity metadata deadline exceeded",
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn object(phase: &str, generation: i64, observed: i64) -> DynamicObject {
        serde_json::from_value(json!({"apiVersion":"data.prokrust.ai/v1beta1","kind":"TableSnapshot","metadata":{"name":"data","namespace":"team-a","uid":"data-uid","generation":generation},"spec":{"data":{}},"status":{"phase":phase,"observedGeneration":observed,"conditions":[]}})).unwrap()
    }
    #[test]
    fn workflow_success_does_not_imply_published_data_and_stale_failure_is_not_current() {
        assert_eq!(
            project("TableSnapshot", &object("Succeeded", 1, 1))
                .unwrap()
                .display_state,
            "Awaiting publication"
        );
        let stale = project("TableSnapshot", &object("Failed", 2, 1)).unwrap();
        assert_eq!(stale.phase, "Failed");
        assert_eq!(stale.display_state, "Reconciling");
        assert!(!stale.published);
    }
    #[test]
    fn deleting_stale_resource_keeps_diagnostic_without_claiming_current_failure() {
        let mut value = object("Failed", 2, 1);
        value.metadata.deletion_timestamp =
            Some(serde_json::from_value(json!("2026-10-30T12:00:00Z")).unwrap());
        value.data["status"]["failure"] =
            json!({"code":"CleanupBlocked","message":"Workflow evidence unavailable"});
        let node = project("TableSnapshot", &value).unwrap();
        assert_eq!(node.display_state, "Deleting");
        assert_eq!(node.stage, "Cleanup and deletion");
        assert_eq!(node.reason_code, "CleanupBlocked");
        assert!(node.message.contains("previous generation"));
        assert!(node.message.contains("Workflow evidence unavailable"));
        assert!(!node.published);
    }
    #[test]
    fn preparation_projects_original_pin_diagnostics_and_actual_ready_counts() {
        let mut value = object("NeedsReview", 1, 1);
        value.data["spec"] = json!({"graphRef":{"name":"commerce"},"tables":{"orders":{"snapshotTemplate":{}},"users":{"snapshotTemplate":{}},"events":{"snapshotTemplate":{}}}});
        value.data["status"]["tables"] = json!({"orders":{"phase":"Ready","reused":true},"users":{"phase":"Failed"},"obsolete":{"phase":"Ready"}});
        value.data["status"]["diagnosticCode"] = json!("PreparationPinChanged");
        value.data["status"]["pinDiagnostic"] = json!({"kind":"Table","name":"users","field":"generation","expected":"1","observed":"2"});
        let node = project("SnapshotPreparation", &value).unwrap();
        assert_eq!(node.display_name, "commerce");
        assert_eq!(node.stage, "Review required");
        assert_eq!(node.reason_code, "PreparationPinChanged");
        assert!(
            node.message
                .contains("1 / 3 table snapshots ready · 1 failed")
        );
        assert!(
            node.message
                .contains("Table/users generation: expected 1; observed 2")
        );
        assert_eq!(
            serde_json::to_value(&node.progress).unwrap()["tablesReady"].as_f64(),
            Some(1.0)
        );
    }
    #[test]
    fn structured_failure_is_generation_bound_and_omits_artifact_details() {
        let mut value = object("Running", 3, 3);
        value.data["status"]["failure"] = json!({
            "stage":"Scheduling","code":"ExecutionPodUnschedulable","retryable":true,
            "message":"No eligible node.","suggestedAction":"Review placement.",
            "at":"2026-11-04T12:00:00Z",
            "details":{"uri":"s3://restricted/private"},
            "relatedResource":{"apiVersion":"v1","kind":"Pod","name":"exact-pod","uid":"pod-uid"}
        });
        value.data["status"]["failureHistory"] = json!([{
            "stage":"Credentials","code":"CREDENTIAL_UNAVAILABLE","retryable":true,
            "message":"Credentials unavailable.","suggestedAction":"Review provider.",
            "at":"2026-11-04T10:00:00Z",
        }]);
        let node = project("TrainingRun", &value).unwrap();
        let progress = serde_json::to_value(&node.progress).unwrap();
        assert_eq!(node.display_state, "Running");
        assert_eq!(node.message, "No eligible node.");
        assert_eq!(progress["failure"]["relatedResource"]["uid"], "pod-uid");
        assert!(progress["failure"].get("details").is_none());
        assert_eq!(
            progress["failureHistory"][0]["code"],
            "CREDENTIAL_UNAVAILABLE"
        );

        value.metadata.generation = Some(4);
        let node = project("TrainingRun", &value).unwrap();
        let progress = serde_json::to_value(&node.progress).unwrap();
        assert!(progress.get("failure").is_none());
        assert!(progress.get("failureHistory").is_none());
        assert!(node.reason_code.is_empty());
    }

    #[test]
    fn workflow_rows_preserve_observed_retry_attempt_exit_and_unstarted_nodes() {
        let mut workflow = object("Failed", 1, 1);
        workflow.data["status"]["nodes"] = json!({
            "retry":{"type":"Retry","displayName":"finalize","phase":"Failed","children":["exit-0","exit-1"]},
            "exit-0":{"type":"Pod","displayName":"finalize(0)","phase":"Failed","outputs":{"exitCode":"30"}},
            "exit-1":{"type":"Pod","displayName":"finalize(1)","phase":"Failed","message":"Provider transport failed","outputs":{"exitCode":"30"}},
            "later":{"type":"Pod","displayName":"publish"}
        });
        let rows = workflow_nodes(
            &workflow,
            &ActivityReference {
                namespace: "tenant".into(),
                kind: "Workflow".into(),
                name: "wf".into(),
                uid: "wf-uid".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let exit = rows.iter().find(|row| row.stage == "finalize(1)").unwrap();
        let progress = serde_json::to_value(&exit.progress).unwrap();
        assert_eq!(progress["attempt"].as_f64(), Some(2.0));
        assert_eq!(progress["exitCode"], "30");
        assert_eq!(progress["retryState"], "Unresolved");
        assert_eq!(progress["retryParentId"], "tenant/Workflow/wf/wf-uid/retry");
        assert_eq!(
            exit.message,
            "Execution failed without an available structured cause."
        );
        let earlier = rows.iter().find(|row| row.stage == "finalize(0)").unwrap();
        assert_eq!(
            serde_json::to_value(&earlier.progress).unwrap()["retryState"],
            "Superseded"
        );
        let later = rows.iter().find(|row| row.stage == "publish").unwrap();
        assert_eq!(later.display_state, "Not started");
        assert!(
            serde_json::to_value(&later.progress)
                .unwrap()
                .get("attempt")
                .is_none()
        );
    }
    #[test]
    fn configured_argo_links_preserve_base_path_and_reject_unsafe_urls() {
        assert_eq!(
            argo_url("https://ops.example/argo/", "tenant", "build-1").as_deref(),
            Some("https://ops.example/argo/workflows/tenant/build-1")
        );
        for base in [
            "javascript:alert(1)",
            "https://user:pass@example/argo",
            "https://example/argo?token=x",
            "https://example/#x",
        ] {
            assert!(argo_url(base, "tenant", "build-1").is_none());
        }
    }
    #[test]
    fn cursor_rejects_changed_inventory_or_scope() {
        let (_, cursor) = page(vec!["a", "b"], 1, "", &json!({"namespace":"one"})).unwrap();
        assert_eq!(
            page(vec!["a", "b"], 1, &cursor, &json!({"namespace":"one"}))
                .unwrap()
                .0,
            vec!["b"]
        );
        assert_eq!(
            page(vec!["a", "b"], 1, &cursor, &json!({"namespace":"two"}))
                .unwrap_err()
                .code,
            ErrorCode::OutOfRange
        );
        assert_eq!(
            page(vec!["a", "c"], 1, &cursor, &json!({"namespace":"one"}))
                .unwrap_err()
                .code,
            ErrorCode::OutOfRange
        );
    }
    #[test]
    fn declared_pending_sources_and_retained_bindings_are_visible_before_children() {
        let mut run = object("WaitingForDependencies", 1, 1);
        run.data["spec"] = json!({"graphSnapshotSource":{"kind":"SnapshotPreparation","name":"future-data"},"modelSource":{"kind":"TrainingStudy","name":"future-study"}});
        let pending = links("PredictionRun", &run);
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].1.as_ref().unwrap().name, "future-data");
        assert!(
            pending
                .iter()
                .all(|entry| entry.1.as_ref().unwrap().uid.is_empty())
        );
        run.data["status"]["sourceBindings"] = json!({"model":{"producer":{"kind":"TrainingStudy","name":"future-study","uid":"original-study"},"output":{"name":"winner","uid":"winner-uid","artifactDigest":"sha256:ignored"}}});
        let bound = links("PredictionRun", &run);
        assert!(bound.iter().any(|entry| {
            entry
                .1
                .as_ref()
                .is_some_and(|r| r.kind == "TrainingStudy" && r.uid == "original-study")
        }));
        assert!(bound.iter().any(|entry| {
            entry
                .1
                .as_ref()
                .is_some_and(|r| r.kind == "Model" && r.uid == "winner-uid")
        }));
    }
    #[test]
    fn planned_preparation_steps_have_no_invented_resource_uid() {
        let mut v = object("Pending", 1, 1);
        v.data["spec"] =
            json!({"tables":{"z":{"snapshotTemplate":{}},"a":{"snapshotTemplate":{}}}});
        let children = links("SnapshotPreparation", &v);
        assert_eq!(
            children.iter().map(|v| v.0.as_str()).collect::<Vec<_>>(),
            vec!["a", "z", "$graph"]
        );
        assert!(children.iter().all(|v| v.1.is_none()));
    }
}
