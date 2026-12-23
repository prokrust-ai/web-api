//! Single-row Prokrust KServe V2 client. The route authorizes the endpoint
//! and pins its model and graph before opening this short-lived client.
use std::time::Duration;

use axum::http::StatusCode;
use prokrust_contracts::{Int64Decimal, validate_sha256_digest};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const CONTRACT: &str = "prokrust.kserve-v2/v2";
const VERSION: &str = "prokrust.model/v2";
const CONTEXT: &str = "prokrust.request-context/v1";
const MAX_CONTROL: usize = 16 * 1024;
const MAX_BODY: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) struct Error {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: &'static str,
}

const INVALID: Error = Error {
    status: StatusCode::BAD_REQUEST,
    code: "INVALID_INFERENCE_REQUEST",
    message: "Check the entity ID, observation time and request context.",
};
const BAD_RESPONSE: Error = Error {
    status: StatusCode::BAD_GATEWAY,
    code: "INVALID_PREDICTOR_RESPONSE",
    message: "The predictor returned an invalid response.",
};
const CHANGED: Error = Error {
    status: StatusCode::CONFLICT,
    code: "PREDICTOR_REVISION_CHANGED",
    message: "The predictor revision changed. Refresh the endpoint.",
};
const UNAVAILABLE: Error = Error {
    status: StatusCode::SERVICE_UNAVAILABLE,
    code: "PREDICTOR_UNAVAILABLE",
    message: "The predictor is unavailable.",
};
const TOO_LARGE: Error = Error {
    status: StatusCode::PAYLOAD_TOO_LARGE,
    code: "INFERENCE_LIMIT_EXCEEDED",
    message: "Reduce the size of the request context.",
};

fn transport(err: reqwest::Error) -> Error {
    if err.is_timeout() {
        Error {
            status: StatusCode::GATEWAY_TIMEOUT,
            code: "PREDICTOR_TIMEOUT",
            message: "The predictor timed out.",
        }
    } else {
        UNAVAILABLE
    }
}

#[derive(Deserialize)]
struct Failure {
    code: String,
    request_id: String,
}

fn failure(status: StatusCode, body: &[u8], id: Option<&str>) -> Error {
    // No raw upstream messages, IDs, headers or URLs cross the API boundary.
    let Ok(e) = serde_json::from_slice::<Failure>(body) else {
        return BAD_RESPONSE;
    };
    if id.is_some_and(|s| s != e.request_id) {
        return BAD_RESPONSE;
    }
    let (code, message) = match (status.as_u16(), e.code.as_str()) {
        (400, "UNKNOWN_ENTITY") => ("UNKNOWN_ENTITY", "Unknown entity ID."),
        (400, "ROOT_NOT_AVAILABLE") => (
            "ROOT_NOT_AVAILABLE",
            "The entity did not exist at this time.",
        ),
        (400, "CUTOFF_OUT_OF_RANGE") => (
            "CUTOFF_OUT_OF_RANGE",
            "The observation time is outside model coverage.",
        ),
        (400, "INVALID_REQUEST_CONTEXT") => (
            "INVALID_REQUEST_CONTEXT",
            "Check the context fields, referenced IDs and event times.",
        ),
        (400, "FORECAST_HISTORY_UNAVAILABLE") => (
            "FORECAST_HISTORY_UNAVAILABLE",
            "Forecast history is unavailable.",
        ),
        (400, "INVALID_INFERENCE_REQUEST") => return INVALID,
        (413, "INFERENCE_LIMIT_EXCEEDED") => return TOO_LARGE,
        (429, "INFERENCE_OVERLOADED") => (
            "INFERENCE_OVERLOADED",
            "The predictor is busy. Retry shortly.",
        ),
        (503, "TEMPORAL_INDEX_WARMING") => (
            "TEMPORAL_INDEX_WARMING",
            "Preparing the index for this observation time.",
        ),
        (503, "INFERENCE_DRAINING" | "MODEL_NOT_READY") => return UNAVAILABLE,
        (507, "TEMPORAL_INDEX_CAPACITY") => (
            "TEMPORAL_INDEX_CAPACITY",
            "The predictor has no space for this observation time.",
        ),
        _ => return BAD_RESPONSE,
    };
    Error {
        status,
        code,
        message,
    }
}

async fn send<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    id: Option<&str>,
) -> Result<T, Error> {
    let mut response = request.send().await.map_err(transport)?;
    let status = response.status();
    let limit = if id.is_some() && status == StatusCode::OK {
        MAX_BODY
    } else {
        MAX_CONTROL
    };
    if response.content_length().is_some_and(|n| n > limit as u64)
        || response.headers().contains_key("content-encoding")
        || response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.split(';').next())
            != Some("application/json")
    {
        return Err(BAD_RESPONSE);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > limit - body.len() {
            return Err(BAD_RESPONSE);
        }
        body.extend_from_slice(&chunk);
    }
    if status != StatusCode::OK {
        return Err(failure(status, &body, id));
    }
    serde_json::from_slice(&body).map_err(|_| BAD_RESPONSE)
}

#[derive(Deserialize, PartialEq)]
struct Revision {
    contract: String,
    model_digest: String,
    graph_digest: String,
    context_contract: Option<String>,
    complete_through_ns: Option<Int64Decimal>,
}

#[derive(Deserialize)]
struct Tensor {
    name: String,
    datatype: String,
    shape: Vec<i64>,
    #[serde(default)]
    data: Vec<Value>,
}

impl Tensor {
    fn is(&self, name: &str, datatype: &str, shape: &[i64]) -> bool {
        self.name == name && self.datatype == datatype && self.shape == shape
    }
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
    versions: [String; 1],
    platform: String,
    parameters: Revision,
    inputs: Vec<Tensor>,
    outputs: Vec<Tensor>,
}

#[derive(Deserialize)]
struct Response {
    id: String,
    model_name: String,
    model_version: String,
    parameters: Revision,
    outputs: Vec<Tensor>,
}

enum Layout {
    Row,
    Regression,
    Classification(i64),
}

pub(super) struct Client {
    pub entity_datatype: &'static str,
    pub temporal: bool,
    pub context: bool,
    pub complete_through_ns: Option<String>,
    http: reqwest::Client,
    endpoint: String,
    base: String,
    revision: Revision,
    layout: Layout,
}

pub(super) fn label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) async fn connect(
    namespace: &str,
    endpoint: &str,
    model_digest: &str,
    graph_digest: &str,
) -> Result<Client, Error> {
    let builder = reqwest::Client::builder();
    #[cfg(test)]
    let builder = match super::tests::PREDICTOR.try_with(|addr| *addr) {
        Ok(addr) => builder.resolve("demo-predictor.test.svc", addr),
        Err(_) => builder,
    };
    open(builder, namespace, endpoint, model_digest, graph_digest).await
}

async fn open(
    builder: reqwest::ClientBuilder,
    namespace: &str,
    endpoint: &str,
    model_digest: &str,
    graph_digest: &str,
) -> Result<Client, Error> {
    if !label(namespace)
        || !label(endpoint)
        || endpoint.len() + "-predictor".len() > 63
        || validate_sha256_digest(model_digest, "model").is_err()
        || validate_sha256_digest(graph_digest, "graph").is_err()
    {
        return Err(INVALID);
    }
    let base = format!("http://{endpoint}-predictor.{namespace}.svc/v2/models/{endpoint}");
    let http = builder
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(transport)?;
    let m: Metadata = send(http.get(&base).timeout(Duration::from_secs(5)), None).await?;
    let rev = m.parameters;
    if m.name != endpoint || rev.model_digest != model_digest || rev.graph_digest != graph_digest {
        return Err(CHANGED);
    }
    if m.platform != "prokrust"
        || m.versions[0] != VERSION
        || rev.contract != CONTRACT
        || m.inputs
            .iter()
            .chain(&m.outputs)
            .any(|t| !t.data.is_empty())
    {
        return Err(BAD_RESPONSE);
    }
    let (entity, rest) = m.inputs.split_first().ok_or(BAD_RESPONSE)?;
    let entity_datatype = ["INT64", "BYTES"]
        .into_iter()
        .find(|ty| entity.is("entity_id", ty, &[-1]))
        .ok_or(BAD_RESPONSE)?;
    let (temporal, context) = match rest {
        [] => (false, false),
        [time] if time.is("timestamp_ns", "INT64", &[-1]) => (true, false),
        [time, payload]
            if time.is("timestamp_ns", "INT64", &[-1]) && payload.is("context", "BYTES", &[-1]) =>
        {
            (true, true)
        }
        _ => return Err(BAD_RESPONSE),
    };
    if rev.context_contract.as_deref() != context.then_some(CONTEXT)
        || rev.complete_through_ns.is_some() != context
    {
        return Err(BAD_RESPONSE);
    }
    let layout = match m.outputs.as_slice() {
        [t] if t.is("predictions", "BYTES", &[-1]) => Layout::Row,
        [t] if !context && t.is("prediction", "FP32", &[-1]) => Layout::Regression,
        [t, p]
            if !context
                && t.is("prediction", "INT64", &[-1])
                && matches!(p.shape.as_slice(), [-1, n] if *n >= 2)
                && p.name == "probabilities"
                && p.datatype == "FP32" =>
        {
            Layout::Classification(p.shape[1])
        }
        _ => return Err(BAD_RESPONSE),
    };
    Ok(Client {
        entity_datatype,
        temporal,
        context,
        complete_through_ns: rev.complete_through_ns.map(|n| n.to_string()),
        http,
        endpoint: endpoint.to_owned(),
        base,
        revision: rev,
        layout,
    })
}

impl Client {
    pub(super) async fn infer(
        &self,
        entity: &str,
        timestamp_ns: Option<&str>,
        context: Option<&str>,
    ) -> Result<Value, Error> {
        if self.temporal != timestamp_ns.is_some()
            || context.is_some() && !self.context
            || entity.len() > 1024
        {
            return Err(INVALID);
        }
        if context.is_some_and(|s| s.len() > MAX_BODY) {
            return Err(TOO_LARGE);
        }
        let key = if self.entity_datatype == "INT64" {
            Scalar::Int64(entity.parse().map_err(|_| INVALID)?)
        } else {
            Scalar::Utf8(entity.to_owned())
        };
        let time = timestamp_ns
            .map(str::parse::<Int64Decimal>)
            .transpose()
            .map_err(|_| INVALID)?;
        let tensor = |name: &str, datatype: &str, value: &str| json!({"name": name, "datatype": datatype, "shape": [1], "data": [value]});
        let mut inputs = vec![tensor("entity_id", self.entity_datatype, entity)];
        if let Some(ns) = timestamp_ns {
            inputs.push(tensor("timestamp_ns", "INT64", ns));
        }
        if let Some(rows) = context {
            inputs.push(tensor("context", "BYTES", rows));
        }
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| UNAVAILABLE)?;
        let id = hex::encode(nonce);
        let body = serde_json::to_vec(&json!({"id": id, "inputs": inputs})).map_err(|_| INVALID)?;
        if body.len() > MAX_BODY {
            return Err(TOO_LARGE);
        }
        let request = self
            .http
            .post(format!("{}/infer", self.base))
            .header("Content-Type", "application/json")
            .body(body);
        let r: Response = send(request, Some(&id)).await?;
        if r.model_name != self.endpoint
            || r.model_version != VERSION
            || r.parameters != self.revision
        {
            return Err(CHANGED);
        }
        if r.id != id {
            return Err(BAD_RESPONSE);
        }
        let row = self.layout.decode(&r.outputs, key, time)?;
        serde_json::to_value(row).map_err(|_| BAD_RESPONSE)
    }
}

// The control plane does not depend on the ML runtime. Mirror its small public
// PredictionRowV2 wire shape so only typed fields reach the browser.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", content = "value", deny_unknown_fields)]
enum Scalar {
    Int64(Int64Decimal),
    Utf8(String),
    Float64(prokrust_contracts::FiniteFloat64),
    TimestampNanosecondUtc(Int64Decimal),
    Boolean(bool),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Scored {
    rank: usize,
    score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<Scalar>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<Scalar>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Window {
    horizon_index: usize,
    start_ns: Int64Decimal,
    end_ns: Int64Decimal,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Prediction {
    Regression(f64),
    Class {
        label: Scalar,
        probabilities: Vec<f64>,
    },
    Labels(Vec<Scored>),
    Links(Vec<Scored>),
    Forecast(Vec<f64>),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    entity_key: Scalar,
    observation_time_ns: Option<Int64Decimal>,
    prediction: Prediction,
    forecast_windows: Vec<Window>,
}

impl Row {
    fn valid(&self) -> bool {
        let windows = &self.forecast_windows;
        if let Prediction::Forecast(values) = &self.prediction {
            let Some(mut previous) = self.observation_time_ns else {
                return false;
            };
            return !values.is_empty()
                && values.len() == windows.len()
                && windows.iter().enumerate().all(|(i, w)| {
                    let valid =
                        w.horizon_index == i && w.start_ns >= previous && w.end_ns > w.start_ns;
                    previous = w.end_ns;
                    valid
                });
        }
        if !windows.is_empty() {
            return false;
        }
        match &self.prediction {
            Prediction::Class { probabilities, .. } => {
                probabilities.len() >= 2
                    && probabilities.iter().all(|x| (0.0..=1.0).contains(x))
                    && (probabilities.iter().sum::<f64>() - 1.0).abs() <= 1e-5
            }
            Prediction::Links(rows) | Prediction::Labels(rows) => {
                let links = matches!(self.prediction, Prediction::Links(_));
                let mut seen = std::collections::HashSet::new();
                rows.iter().enumerate().all(|(i, row)| {
                    let item = match (&row.key, &row.label, links) {
                        (Some(k @ (Scalar::Int64(_) | Scalar::Utf8(_))), None, true) => k,
                        (None, Some(label), false) => label,
                        _ => return false,
                    };
                    row.rank == i + 1
                        && (0.0..=1.0).contains(&row.score)
                        && (i == 0 || rows[i - 1].score >= row.score)
                        && serde_json::to_vec(item).is_ok_and(|key| seen.insert(key))
                })
            }
            Prediction::Regression(_) => true,
            Prediction::Forecast(_) => false,
        }
    }
}

impl Layout {
    fn decode(
        &self,
        outputs: &[Tensor],
        key: Scalar,
        time: Option<Int64Decimal>,
    ) -> Result<Row, Error> {
        let t = outputs
            .first()
            .filter(|x| x.data.len() == 1)
            .ok_or(BAD_RESPONSE)?;
        let value = &t.data[0];
        // Older scalar tensors lack per-row identity. The checked request ID
        // and single-element shape bind them to the request's key and time.
        let legacy = |key, prediction| Row {
            entity_key: key,
            observation_time_ns: time,
            prediction,
            forecast_windows: vec![],
        };
        let row = match (self, outputs) {
            (Self::Row, [_]) if t.is("predictions", "BYTES", &[1]) => {
                let row: Row = serde_json::from_str(value.as_str().ok_or(BAD_RESPONSE)?)
                    .map_err(|_| BAD_RESPONSE)?;
                if row.entity_key != key || row.observation_time_ns != time {
                    return Err(BAD_RESPONSE);
                }
                row
            }
            (Self::Regression, [_]) if t.is("prediction", "FP32", &[1]) => legacy(
                key,
                Prediction::Regression(value.as_f64().ok_or(BAD_RESPONSE)?),
            ),
            (Self::Classification(n), [_, p])
                if t.is("prediction", "INT64", &[1])
                    && p.is("probabilities", "FP32", &[1, *n])
                    && p.data.len() as i64 == *n =>
            {
                let index = value
                    .as_i64()
                    .filter(|i| (0..*n).contains(i))
                    .ok_or(BAD_RESPONSE)?;
                let probabilities = p
                    .data
                    .iter()
                    .map(Value::as_f64)
                    .collect::<Option<Vec<_>>>()
                    .ok_or(BAD_RESPONSE)?;
                legacy(
                    key,
                    Prediction::Class {
                        label: Scalar::Int64(Int64Decimal::new(index)),
                        probabilities,
                    },
                )
            }
            _ => return Err(BAD_RESPONSE),
        };
        row.valid().then_some(row).ok_or(BAD_RESPONSE)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use axum::{Json, Router, http::HeaderMap, routing::get};
    use std::net::{Ipv4Addr, SocketAddr};

    // Only the resolver differs from production. Exercise the exact service
    // hostname, paths, headers and validation against an ephemeral listener.
    async fn local(port: u16, name: &str, model: &str, graph: &str) -> Result<Client, Error> {
        assert_ne!(port, 0);
        let builder = reqwest::Client::builder().resolve(
            &format!("{name}-predictor.test.svc"),
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        );
        open(builder, "test", name, model, graph).await
    }

    #[tokio::test]
    #[ignore = "requires an operator-supplied kubectl port-forward to a predictor"]
    async fn live_port_forward() {
        let var = |name: &str| std::env::var(format!("PLAYGROUND_{name}"));
        let c = local(
            var("PORT").unwrap().parse().unwrap(),
            &var("ENDPOINT").unwrap(),
            &var("MODEL_DIGEST").unwrap(),
            &var("GRAPH_DIGEST").unwrap(),
        )
        .await
        .unwrap();
        let entity = var("ENTITY").unwrap();
        let timestamp = var("TIMESTAMP_NS").ok();
        let before = c.infer(&entity, timestamp.as_deref(), None).await.unwrap();
        if let Ok(context) = var("CONTEXT") {
            let after = c
                .infer(&entity, timestamp.as_deref(), Some(&context))
                .await
                .unwrap();
            let repeated = c.infer(&entity, timestamp.as_deref(), None).await.unwrap();
            assert!(
                before == repeated,
                "request-local context altered the baseline"
            );
            eprintln!("isolated context, prediction changed = {}", before != after);
        }
    }

    pub(in crate::playground) const MODEL: &str =
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    pub(in crate::playground) const GRAPH: &str =
        "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    pub(in crate::playground) const NS: &str = "1322060519000000000";
    pub(in crate::playground) const ENTITY: &str = "9007199254740993";
    pub(in crate::playground) const PURCHASE: &str =
        r#"{"invoice_lines":[{"id":900000002,"invoice_id":null,"product_id":229}]}"#;

    pub(in crate::playground) fn revision() -> Value {
        json!({"contract":CONTRACT,"model_digest":MODEL,"graph_digest":GRAPH,
               "context_contract":CONTEXT,"complete_through_ns": NS})
    }

    pub(in crate::playground) fn metadata() -> Value {
        json!({"name":"demo","platform":"prokrust","versions":[VERSION],"parameters":revision(),
            "inputs":[{"name":"entity_id","datatype":"INT64","shape":[-1]},
                      {"name":"timestamp_ns","datatype":"INT64","shape":[-1]},
                      {"name":"context","datatype":"BYTES","shape":[-1]}],
            "outputs":[{"name":"predictions","datatype":"BYTES","shape":[-1]}]})
    }

    pub(in crate::playground) fn row() -> Value {
        json!({"entityKey":{"type":"Int64","value":ENTITY},"observationTimeNs":NS,"forecastWindows":[],
            "prediction":{"kind":"links","value":[{"key":{"type":"Utf8","value":"sku"},"score":0.8,"rank":1}]}})
    }

    pub(in crate::playground) async fn serve(router: Router) -> u16 {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        port
    }

    #[tokio::test]
    async fn pinned_request_round_trip_and_mismatches() {
        let app = Router::new()
            .route("/v2/models/demo", get(|| async { Json(metadata()) }))
            .route("/v2/models/demo/infer", axum::routing::post(|h: HeaderMap, Json(req): Json<Value>| async move {
                assert_eq!(h["host"], "demo-predictor.test.svc");
                assert!(!h.contains_key("authorization") && !h.contains_key("cookie"));
                let inputs = &req["inputs"];
                assert_eq!(inputs[1], json!({"name":"timestamp_ns","datatype":"INT64","shape":[1],"data":[NS]}));
                let mut r = json!({"id":req["id"],"model_name":"demo","model_version":VERSION,
                    "parameters":revision(),"outputs":[{"name":"predictions","shape":[1],
                    "datatype":"BYTES","data":[row().to_string()]}]});
                match inputs[0]["data"][0].as_str().unwrap() {
                    ENTITY => {
                        assert_eq!(inputs[0]["datatype"], "INT64");
                        assert_eq!(inputs[2], json!({"name":"context","datatype":"BYTES","shape":[1],"data":[PURCHASE]}));
                    }
                    "1" => r["parameters"]["model_digest"] = json!(GRAPH),
                    "2" => r["parameters"]["graph_digest"] = json!(MODEL),
                    "3" => r["model_name"] = json!("other"),
                    "4" => r["id"] = json!("replayed"),
                    "5" => r["outputs"][0]["shape"] = json!([2]),
                    _ => (), // Different entity key in the row.
                }
                Json(r)
            }));
        let port = serve(app).await;
        assert_eq!(
            local(port, "demo", GRAPH, MODEL)
                .await
                .err()
                .unwrap()
                .status,
            StatusCode::CONFLICT
        );
        let c = local(port, "demo", MODEL, GRAPH).await.unwrap();
        assert!(c.context && c.temporal);
        assert_eq!(c.complete_through_ns.as_deref(), Some(NS));
        assert_eq!(
            c.infer(ENTITY, Some(NS), Some(PURCHASE)).await.unwrap(),
            row()
        );
        for key in ["1", "2", "3", "4", "5", "6"] {
            let err = c.infer(key, Some(NS), None).await.unwrap_err();
            assert_eq!(
                err.code,
                if key <= "3" {
                    CHANGED.code
                } else {
                    BAD_RESPONSE.code
                }
            );
        }
        assert!(c.infer("001", Some(NS), None).await.is_err());
        assert!(c.infer(ENTITY, None, None).await.is_err());
        assert_eq!(
            c.infer(ENTITY, Some(NS), Some(&"x".repeat(MAX_BODY)))
                .await
                .unwrap_err()
                .code,
            TOO_LARGE.code
        );
    }

    #[tokio::test]
    async fn no_authority_injection_redirects_or_oversized_responses() {
        for name in [
            "",
            "d.other",
            "../path",
            "http://other",
            "host:80",
            "a@b",
            "a?",
            "a#",
            "-a",
            "a-",
        ] {
            assert_eq!(
                connect("test", name, MODEL, GRAPH)
                    .await
                    .err()
                    .unwrap()
                    .code,
                INVALID.code
            );
            assert_eq!(
                connect(name, "demo", MODEL, GRAPH)
                    .await
                    .err()
                    .unwrap()
                    .code,
                INVALID.code
            );
        }
        let app = Router::new()
            .route("/v2/models/demo", get(|| async { Json(metadata()) }))
            .route(
                "/v2/models/redirect",
                get(|| async { axum::response::Redirect::temporary("/v2/models/demo") }),
            )
            .route(
                "/v2/models/large",
                get(|| async {
                    let chunks = futures::stream::iter([
                        Ok::<_, std::io::Error>(metadata().to_string()),
                        Ok(" ".repeat(MAX_CONTROL)),
                    ]);
                    (
                        [("content-type", "application/json")],
                        axum::body::Body::from_stream(chunks),
                    )
                }),
            );
        let port = serve(app).await;
        for name in ["redirect", "large"] {
            assert_eq!(
                local(port, name, MODEL, GRAPH).await.err().unwrap().code,
                BAD_RESPONSE.code
            );
        }
    }

    #[test]
    fn safe_errors_preserve_only_expected_status_and_code() {
        let body = br#"{"code":"TEMPORAL_INDEX_WARMING","error":"private","request_id":"a"}"#;
        let warming = failure(StatusCode::SERVICE_UNAVAILABLE, body, Some("a"));
        assert_eq!(warming.code, "TEMPORAL_INDEX_WARMING");
        assert!(!format!("{warming:?}").contains("private"));
        assert_eq!(
            failure(StatusCode::SERVICE_UNAVAILABLE, body, Some("b")).code,
            BAD_RESPONSE.code
        );
        assert_eq!(
            failure(StatusCode::BAD_REQUEST, body, Some("a")).code,
            BAD_RESPONSE.code
        );
        assert_eq!(
            failure(StatusCode::BAD_GATEWAY, b"private", None).code,
            BAD_RESPONSE.code
        );
    }

    #[test]
    fn static_utf8_legacy_and_typed_tasks() {
        let key = || Scalar::Utf8("雪".to_owned());
        let decode = |layout: Layout, data: Value| {
            let outputs: Vec<Tensor> = serde_json::from_value(data).unwrap();
            layout.decode(&outputs, key(), None).map(|row| json!(row))
        };
        let regression = json!([{"name":"prediction","shape":[1],"datatype":"FP32","data":[-3.5]}]);
        assert_eq!(
            decode(Layout::Regression, regression).unwrap()["prediction"]["value"],
            -3.5
        );
        let class = json!([{"name":"prediction","shape":[1],"datatype":"INT64","data":[1]},
            {"name":"probabilities","shape":[1,2],"datatype":"FP32","data":[0.2,0.8]}]);
        assert_eq!(
            decode(Layout::Classification(2), class.clone()).unwrap()["prediction"]["value"]["label"]
                ["value"],
            "1"
        );
        assert!(decode(Layout::Classification(3), class).is_err());
        let mut r = row();
        r["entityKey"] = json!(key());
        r["observationTimeNs"] = Value::Null;
        r["prediction"] = json!({"kind":"labels","value":[{"label":{"type":"Boolean","value":true},"rank":1,"score":0.6}]});
        let tensor = |v: &Value| json!([{"name":"predictions","shape":[1],"datatype":"BYTES","data":[v.to_string()]}]);
        assert_eq!(decode(Layout::Row, tensor(&r)).unwrap(), r);
        r["observationTimeNs"] = json!(NS);
        assert!(decode(Layout::Row, tensor(&r)).is_err());
        r["prediction"] = json!({"kind":"forecast","value":[7.]});
        r["forecastWindows"] =
            json!([{"horizonIndex":0,"startNs":NS,"endNs":"1322060520000000000"}]);
        assert!(serde_json::from_value::<Row>(r.clone()).unwrap().valid());
        r["forecastWindows"][0]["endNs"] = json!(NS);
        assert!(!serde_json::from_value::<Row>(r).unwrap().valid());
    }
}
