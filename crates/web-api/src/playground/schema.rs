//! Optional form hints from the caller-visible graph pinned by the endpoint.
//! Missing permissions or edits to a source definition fall back to raw JSON.
use futures::future::join_all;
use kube::{Api, Client, Resource};
use prokrust_api::{
    Graph, GraphSnapshot, InferenceEndpoint, PinnedResourceReference, RequestContext, Table,
    TableSnapshot,
};
use serde_json::{Value, json};
use std::time::Duration;

fn matches_pin(resource: &impl Resource, pin: &PinnedResourceReference) -> bool {
    let meta = resource.meta();
    meta.uid.as_ref() == Some(&pin.uid)
        && meta.name.as_ref() == Some(&pin.name)
        && meta.generation == Some(pin.generation)
        && meta.deletion_timestamp.is_none()
}

async fn graph(
    caller: Client,
    ns: &str,
    endpoint: &InferenceEndpoint,
) -> Option<(GraphSnapshot, Graph)> {
    let pin = &endpoint
        .status
        .as_ref()?
        .resolved
        .as_ref()?
        .graph_snapshot_ref;
    crate::kubernetes::validate_identity(ns, &pin.name).ok()?;
    let snapshot = Api::<GraphSnapshot>::namespaced(caller.clone(), ns)
        .get(&pin.name)
        .await
        .ok()?;
    if !matches_pin(&snapshot, pin) {
        return None;
    }
    let pin = &snapshot.spec.data.graph_ref;
    crate::kubernetes::validate_identity(ns, &pin.name).ok()?;
    let graph = Api::<Graph>::namespaced(caller, ns)
        .get(&pin.name)
        .await
        .ok()?;
    matches_pin(&graph, pin).then_some((snapshot, graph))
}

async fn columns(
    caller: Client,
    ns: &str,
    snapshot: &GraphSnapshot,
    graph: &Graph,
    alias: &str,
) -> Option<Value> {
    let published = snapshot.spec.data.table_snapshots.get(alias)?;
    crate::kubernetes::validate_identity(ns, &published.name).ok()?;
    let snapshot = Api::<TableSnapshot>::namespaced(caller.clone(), ns)
        .get(&published.name)
        .await
        .ok()?;
    if snapshot.metadata.uid.as_ref() != Some(&published.uid)
        || snapshot.metadata.deletion_timestamp.is_some()
    {
        return None;
    }
    let pin = &snapshot.spec.data.table_ref;
    if graph.spec.tables.get(alias)?.table_ref.name != pin.name {
        return None;
    }
    crate::kubernetes::validate_identity(ns, &pin.name).ok()?;
    let table = Api::<Table>::namespaced(caller, ns)
        .get(&pin.name)
        .await
        .ok()?;
    if !matches_pin(&table, pin) {
        return None;
    }
    let mut columns = Vec::new();
    for col in &table.spec.columns {
        let mut field = json!({"name":col.name,"physicalType":col.physical_type});
        field["role"] = if col.name == table.spec.primary_key {
            json!("key")
        } else if table.spec.event_time.as_ref() == Some(&col.name) {
            json!("time")
        } else if let Some(r) = graph
            .spec
            .relations
            .iter()
            .find(|r| r.source.table == alias && r.source.column == col.name)
        {
            field["destination"] = json!(r.destination.table);
            json!("relation")
        } else if col.feature {
            json!("feature")
        } else {
            continue;
        };
        columns.push(field);
    }
    Some(Value::Array(columns))
}

pub(super) async fn tables(
    caller: Client,
    ns: &str,
    endpoint: &InferenceEndpoint,
    policy: &RequestContext,
) -> Value {
    let mut result: Vec<_> = policy
        .tables
        .iter()
        .map(|t| json!({"alias":t.alias, "maxRows":t.max_rows}))
        .collect();
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        let Some((snapshot, graph)) = graph(caller.clone(), ns, endpoint).await else {
            return;
        };
        for (batch, items) in policy.tables.chunks(4).take(4).zip(result.chunks_mut(4)) {
            let hints = join_all(
                batch
                    .iter()
                    .map(|t| columns(caller.clone(), ns, &snapshot, &graph, &t.alias)),
            )
            .await;
            for (item, hint) in items.iter_mut().zip(hints) {
                if let Some(fields) = hint {
                    item["columns"] = fields;
                }
            }
        }
    })
    .await;
    Value::Array(result)
}
