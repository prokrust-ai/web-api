use std::sync::Arc;

use axum::{Router as AxumRouter, routing::get};
use connectrpc::{RequestContext, Response, Router, ServiceRequest, ServiceResult, ServiceStream};
use kube::Config;

use crate::{
    connect::prokrust::api::v1alpha1::{CatalogService, PredictionService, TrainingService},
    kubernetes::{Kind, Kubernetes},
    proto::prokrust::api::v1alpha1::{
        CancelBuildResponse, CancelResourceRequest, CreateResourceRequest, DeleteResourceRequest,
        DeleteResourceResponse, DownloadArtifactFileRequest, DownloadArtifactFileResponse,
        ExportTrainingDiagnosticsRequest, GetActivityExecutionRequest,
        GetActivityExecutionResponse, GetActivityRequest, GetActivityResponse, GetArtifactRequest,
        GetNamespaceSetupRequest, GetNamespaceSetupResponse, GetResourceRequest,
        GetTableSnapshotProfileRequest, GetTableSnapshotProfileResponse,
        GetTrainingDiagnosticEventsRequest, GetTrainingDiagnosticsSummaryRequest,
        GetTrainingMetricSeriesRequest, InspectSourceRequest, InspectSourceResponse,
        ListActivitiesRequest, ListActivitiesResponse, ListArtifactFilesRequest,
        ListArtifactFilesResponse, ListLogTargetsRequest, ListLogTargetsResponse,
        ListResourcesRequest, ListResourcesResponse, ListSnapshotHistoryRequest,
        ListSnapshotHistoryResponse, PreviewArtifactRequest, PreviewArtifactResponse,
        PreviewTableRequest, PreviewTableResponse, Resource, RetrySnapshotPreparationRequest,
        RetrySnapshotRequest, ReviewDeletionRequest, ReviewDeletionResponse,
        SetResourceTitleRequest, StreamLogsRequest, StreamLogsResponse,
        TrainingDiagnosticEventsResponse, TrainingDiagnosticsExportResponse,
        TrainingDiagnosticsSummaryResponse, TrainingMetricSeriesResponse, TrainingReportResponse,
        UpdateResourceRequest, WatchResourceRequest, WatchResourceResponse,
    },
};

pub fn router(config: Arc<Config>) -> AxumRouter {
    router_with_placement(config, crate::WorkloadPlacementProfile::default())
}

pub fn router_with_placement(
    config: Arc<Config>,
    placement: crate::WorkloadPlacementProfile,
) -> AxumRouter {
    let system_namespace = config.default_namespace.clone();
    let state = Arc::new(Kubernetes::new((*config).clone()).with_workload_placement(placement));
    let connect = Router::new()
        .add_service(Arc::new(Catalog {
            state: state.clone(),
        }))
        .add_service(Arc::new(crate::connectors::Catalog {
            state: state.clone(),
        }))
        .add_service(Arc::new(crate::connectors::Profiles {
            state: state.clone(),
        }))
        .add_service(Arc::new(Training {
            state: state.clone(),
        }))
        .add_service(Arc::new(Prediction {
            state: state.clone(),
        }))
        .add_service(Arc::new(crate::licensing::Licensing {
            state: state.clone(),
            system_namespace,
        }));
    crate::session::mount(
        AxumRouter::new()
            .merge(crate::performance::routes(state.clone()))
            .merge(crate::playground::routes(state.clone()))
            .route("/healthz", get(|| async { "ok" }))
            .route("/readyz", get(|| async { "ok" }))
            .fallback_service(connect.into_axum_service()),
        state,
    )
}

// The cursor is caller-bound paging state, never read authority. Reuse the
// current bearer or HttpOnly session identity so replicas can accept pages.
fn training_cursor_key(ctx: &RequestContext) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"prokrust.training-diagnostics.cursor/v1\0");
    if let Some(credential) = ctx.header("authorization") {
        hasher.update(credential.as_bytes());
    } else if let Some(cookie) = ctx.header("cookie").and_then(|value| value.to_str().ok()) {
        for value in cookie
            .split(';')
            .filter_map(|entry| entry.trim().strip_prefix("__Host-prokrust-session="))
        {
            hasher.update(value.as_bytes());
        }
    }
    if let Some(principal) = ctx
        .extensions()
        .get::<crate::auth::access::CallerPrincipal>()
    {
        hasher.update(b"\0");
        hasher.update(principal.namespace_uid.as_bytes());
    }
    hasher.finalize().into()
}

struct Catalog {
    state: Arc<Kubernetes>,
}
struct Training {
    state: Arc<Kubernetes>,
}
struct Prediction {
    state: Arc<Kubernetes>,
}

macro_rules! create {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, CreateResourceRequest>,
        ) -> ServiceResult<Resource> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .create(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! update {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, UpdateResourceRequest>,
        ) -> ServiceResult<Resource> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .update(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! get {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, GetResourceRequest>,
        ) -> ServiceResult<Resource> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .get(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! list {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, ListResourcesRequest>,
        ) -> ServiceResult<ListResourcesResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .list(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! watch {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, WatchResourceRequest>,
        ) -> ServiceResult<ServiceStream<WatchResourceResponse>> {
            let client = self.state.client(&ctx)?;
            Response::stream_ok(
                self.state
                    .watch(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! cancel {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, CancelResourceRequest>,
        ) -> ServiceResult<Resource> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .cancel(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! remove {
    ($method:ident, $kind:literal) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, DeleteResourceRequest>,
        ) -> ServiceResult<DeleteResourceResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(crate::deletion::remove(client, $kind, req.to_owned_message()).await?)
        }
    };
}

macro_rules! retired_connection {
    ($method:ident, $request:ty, $response:ty) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            _req: ServiceRequest<'_, $request>,
        ) -> ServiceResult<$response> {
            self.state.client(&ctx)?;
            Err(connectrpc::ConnectError::unimplemented(
                "Use the provider catalog APIs for source connections",
            ))
        }
    };
}

macro_rules! targets {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, ListLogTargetsRequest>,
        ) -> ServiceResult<ListLogTargetsResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .log_targets(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! logs {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, StreamLogsRequest>,
        ) -> ServiceResult<ServiceStream<StreamLogsResponse>> {
            let client = self.state.client(&ctx)?;
            Response::stream_ok(
                self.state
                    .logs(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}

macro_rules! artifact_files {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, ListArtifactFilesRequest>,
        ) -> ServiceResult<ListArtifactFilesResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .artifact_files(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! preview {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, PreviewArtifactRequest>,
        ) -> ServiceResult<PreviewArtifactResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .preview_artifact(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! download {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, DownloadArtifactFileRequest>,
        ) -> ServiceResult<ServiceStream<DownloadArtifactFileResponse>> {
            let client = self.state.client(&ctx)?;
            Response::stream_ok(
                self.state
                    .download_artifact(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}
macro_rules! report {
    ($method:ident, $kind:expr) => {
        async fn $method(
            &self,
            ctx: RequestContext,
            req: ServiceRequest<'_, GetArtifactRequest>,
        ) -> ServiceResult<TrainingReportResponse> {
            let client = self.state.client(&ctx)?;
            Response::ok(
                self.state
                    .training_report(client, $kind, req.to_owned_message())
                    .await?,
            )
        }
    };
}

#[allow(refining_impl_trait)]
impl CatalogService for Catalog {
    create!(create_ballista_cluster, Kind::BallistaCluster);
    get!(get_ballista_cluster, Kind::BallistaCluster);
    update!(update_ballista_cluster, Kind::BallistaCluster);
    create!(create_snapshot_build, Kind::SnapshotBuild);
    get!(get_snapshot_build, Kind::SnapshotBuild);
    list!(list_snapshot_builds, Kind::SnapshotBuild);
    watch!(watch_snapshot_build, Kind::SnapshotBuild);
    remove!(delete_snapshot_build, "SnapshotBuild");
    targets!(list_snapshot_build_log_targets, Kind::SnapshotBuild);
    logs!(stream_snapshot_build_logs, Kind::SnapshotBuild);
    async fn cancel_snapshot_build(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CancelResourceRequest>,
    ) -> ServiceResult<CancelBuildResponse> {
        Response::ok(
            crate::snapshot_build::cancel(self.state.client(&ctx)?, req.to_owned_message()).await?,
        )
    }
    async fn retry_snapshot(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, RetrySnapshotRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_build::retry(
                &self.state,
                self.state.client(&ctx)?,
                req.to_owned_message(),
            )
            .await?,
        )
    }
    async fn cancel_snapshot_preparation(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CancelResourceRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_preparation::cancel(self.state.client(&ctx)?, req.to_owned_message())
                .await?,
        )
    }
    async fn list_activities(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ListActivitiesRequest>,
    ) -> ServiceResult<ListActivitiesResponse> {
        Response::ok(crate::activity::list(self.state.client(&ctx)?, req.to_owned_message()).await?)
    }
    async fn get_activity(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetActivityRequest>,
    ) -> ServiceResult<GetActivityResponse> {
        Response::ok(crate::activity::get(self.state.client(&ctx)?, req.to_owned_message()).await?)
    }
    async fn get_activity_execution(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetActivityExecutionRequest>,
    ) -> ServiceResult<GetActivityExecutionResponse> {
        Response::ok(
            crate::activity::execution(self.state.client(&ctx)?, req.to_owned_message()).await?,
        )
    }
    async fn get_table_snapshot_profile(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetTableSnapshotProfileRequest>,
    ) -> ServiceResult<GetTableSnapshotProfileResponse> {
        Response::ok(
            self.state
                .snapshot_profile(self.state.client(&ctx)?, req.to_owned_message())
                .await?,
        )
    }
    list!(list_snapshot_preparations, Kind::SnapshotPreparation);
    async fn set_resource_title(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, SetResourceTitleRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(crate::title::set(self.state.client(&ctx)?, req.to_owned_message()).await?)
    }
    async fn review_deletion(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ReviewDeletionRequest>,
    ) -> ServiceResult<ReviewDeletionResponse> {
        Response::ok(
            crate::deletion::review(self.state.client(&ctx)?, req.to_owned_message()).await?,
        )
    }
    async fn list_snapshot_history(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ListSnapshotHistoryRequest>,
    ) -> ServiceResult<ListSnapshotHistoryResponse> {
        Response::ok(
            tokio::time::timeout(
                std::time::Duration::from_secs(15),
                crate::snapshot_history::list(self.state.client(&ctx)?, req.to_owned_message()),
            )
            .await
            .map_err(|_| {
                connectrpc::ConnectError::new(
                    connectrpc::ErrorCode::DeadlineExceeded,
                    "Snapshot history inventory deadline exceeded",
                )
            })??,
        )
    }
    async fn preview_snapshot_preparation(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CreateResourceRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_preparation::preview(
                &self.state,
                self.state.client(&ctx)?,
                req.to_owned_message(),
            )
            .await?,
        )
    }
    async fn create_snapshot_preparation(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CreateResourceRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_preparation::create(
                &self.state,
                self.state.client(&ctx)?,
                req.to_owned_message(),
            )
            .await?,
        )
    }
    async fn get_snapshot_preparation(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetResourceRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_preparation::get(self.state.client(&ctx)?, req.to_owned_message())
                .await?,
        )
    }
    async fn retry_snapshot_preparation(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, RetrySnapshotPreparationRequest>,
    ) -> ServiceResult<Resource> {
        Response::ok(
            crate::snapshot_preparation::retry(
                &self.state,
                self.state.client(&ctx)?,
                req.to_owned_message(),
            )
            .await?,
        )
    }

    retired_connection!(
        delete_s3_connection,
        DeleteResourceRequest,
        DeleteResourceResponse
    );
    retired_connection!(
        delete_gcs_connection,
        DeleteResourceRequest,
        DeleteResourceResponse
    );
    retired_connection!(
        delete_big_query_connection,
        DeleteResourceRequest,
        DeleteResourceResponse
    );
    retired_connection!(
        delete_catalog_connection,
        DeleteResourceRequest,
        DeleteResourceResponse
    );
    remove!(delete_artifact_store, "ArtifactStore");
    remove!(delete_prokrust_policy, "ProkrustPolicy");
    remove!(delete_ballista_cluster, "BallistaCluster");
    remove!(delete_table, "Table");
    remove!(delete_graph, "Graph");
    remove!(delete_table_snapshot, "TableSnapshot");
    remove!(delete_graph_snapshot, "GraphSnapshot");
    remove!(delete_prediction_query, "PredictionQuery");
    remove!(delete_snapshot_preparation, "SnapshotPreparation");
    create!(create_artifact_store, Kind::ArtifactStore);
    get!(get_artifact_store, Kind::ArtifactStore);
    create!(create_prokrust_policy, Kind::ProkrustPolicy);
    get!(get_prokrust_policy, Kind::ProkrustPolicy);
    update!(update_prokrust_policy, Kind::ProkrustPolicy);

    async fn get_namespace_setup(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetNamespaceSetupRequest>,
    ) -> ServiceResult<GetNamespaceSetupResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(crate::setup::read(&self.state, client, req.namespace).await?)
    }

    retired_connection!(create_s3_connection, CreateResourceRequest, Resource);
    retired_connection!(get_s3_connection, GetResourceRequest, Resource);
    retired_connection!(
        list_s3_connections,
        ListResourcesRequest,
        ListResourcesResponse
    );

    retired_connection!(create_gcs_connection, CreateResourceRequest, Resource);
    retired_connection!(get_gcs_connection, GetResourceRequest, Resource);
    retired_connection!(
        list_gcs_connections,
        ListResourcesRequest,
        ListResourcesResponse
    );

    retired_connection!(create_big_query_connection, CreateResourceRequest, Resource);
    retired_connection!(get_big_query_connection, GetResourceRequest, Resource);
    retired_connection!(
        list_big_query_connections,
        ListResourcesRequest,
        ListResourcesResponse
    );

    retired_connection!(create_catalog_connection, CreateResourceRequest, Resource);
    retired_connection!(get_catalog_connection, GetResourceRequest, Resource);
    retired_connection!(
        list_catalog_connections,
        ListResourcesRequest,
        ListResourcesResponse
    );

    create!(create_table, Kind::Table);
    update!(update_table, Kind::Table);
    get!(get_table, Kind::Table);
    list!(list_tables, Kind::Table);

    async fn inspect_source(
        &self,
        ctx: RequestContext,
        _req: ServiceRequest<'_, InspectSourceRequest>,
    ) -> ServiceResult<InspectSourceResponse> {
        self.state.client(&ctx)?;
        Err(connectrpc::ConnectError::unimplemented(
            "Use ProviderCatalogService/InspectConnectorSource",
        ))
    }

    async fn preview_table(
        &self,
        ctx: RequestContext,
        _req: ServiceRequest<'_, PreviewTableRequest>,
    ) -> ServiceResult<PreviewTableResponse> {
        self.state.client(&ctx)?;
        Err(connectrpc::ConnectError::unimplemented(
            "Start a bounded Sample profile for preview",
        ))
    }

    create!(create_table_snapshot, Kind::TableSnapshot);
    get!(get_table_snapshot, Kind::TableSnapshot);
    list!(list_table_snapshots, Kind::TableSnapshot);
    watch!(watch_table_snapshot, Kind::TableSnapshot);
    cancel!(cancel_table_snapshot, Kind::TableSnapshot);
    targets!(list_table_snapshot_log_targets, Kind::TableSnapshot);
    logs!(stream_table_snapshot_logs, Kind::TableSnapshot);
    artifact_files!(list_table_snapshot_files, Kind::TableSnapshot);
    preview!(preview_table_snapshot, Kind::TableSnapshot);
    download!(download_table_snapshot_file, Kind::TableSnapshot);

    async fn get_table_snapshot_conversion_report(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, crate::proto::prokrust::api::v1alpha1::GetConversionReportRequest>,
    ) -> ServiceResult<crate::proto::prokrust::api::v1alpha1::ConversionReportResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(
            self.state
                .conversion_report(client, req.to_owned_message())
                .await?,
        )
    }

    create!(create_graph, Kind::Graph);
    update!(update_graph, Kind::Graph);
    get!(get_graph, Kind::Graph);
    list!(list_graphs, Kind::Graph);

    create!(create_graph_snapshot, Kind::GraphSnapshot);
    get!(get_graph_snapshot, Kind::GraphSnapshot);
    list!(list_graph_snapshots, Kind::GraphSnapshot);
    watch!(watch_graph_snapshot, Kind::GraphSnapshot);
    cancel!(cancel_graph_snapshot, Kind::GraphSnapshot);
    targets!(list_graph_snapshot_log_targets, Kind::GraphSnapshot);
    logs!(stream_graph_snapshot_logs, Kind::GraphSnapshot);

    create!(create_prediction_query, Kind::PredictionQuery);
    update!(update_prediction_query, Kind::PredictionQuery);
    get!(get_prediction_query, Kind::PredictionQuery);
    list!(list_prediction_queries, Kind::PredictionQuery);
}

#[allow(refining_impl_trait)]
impl TrainingService for Training {
    remove!(delete_training_run, "TrainingRun");
    remove!(delete_training_study, "TrainingStudy");
    remove!(delete_model, "Model");
    create!(create_training_run, Kind::TrainingRun);
    get!(get_training_run, Kind::TrainingRun);
    list!(list_training_runs, Kind::TrainingRun);
    watch!(watch_training_run, Kind::TrainingRun);
    cancel!(cancel_training_run, Kind::TrainingRun);
    targets!(list_training_run_log_targets, Kind::TrainingRun);
    logs!(stream_training_run_logs, Kind::TrainingRun);
    report!(get_training_run_report, Kind::TrainingRun);
    async fn get_training_diagnostics_summary(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetTrainingDiagnosticsSummaryRequest>,
    ) -> ServiceResult<TrainingDiagnosticsSummaryResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(
            self.state
                .training_diagnostics_summary(client, req.to_owned_message())
                .await?,
        )
    }

    async fn get_training_metric_series(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetTrainingMetricSeriesRequest>,
    ) -> ServiceResult<TrainingMetricSeriesResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(
            self.state
                .training_metric_series(client, req.to_owned_message(), training_cursor_key(&ctx))
                .await?,
        )
    }

    async fn get_training_diagnostic_events(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetTrainingDiagnosticEventsRequest>,
    ) -> ServiceResult<TrainingDiagnosticEventsResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(
            self.state
                .training_diagnostic_events(
                    client,
                    req.to_owned_message(),
                    training_cursor_key(&ctx),
                )
                .await?,
        )
    }

    async fn export_training_diagnostics(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ExportTrainingDiagnosticsRequest>,
    ) -> ServiceResult<TrainingDiagnosticsExportResponse> {
        let client = self.state.client(&ctx)?;
        Response::ok(
            self.state
                .export_training_diagnostics(
                    client,
                    req.to_owned_message(),
                    training_cursor_key(&ctx),
                )
                .await?,
        )
    }

    create!(create_training_study, Kind::TrainingStudy);
    get!(get_training_study, Kind::TrainingStudy);
    list!(list_training_studies, Kind::TrainingStudy);
    watch!(watch_training_study, Kind::TrainingStudy);
    cancel!(cancel_training_study, Kind::TrainingStudy);

    get!(get_model, Kind::Model);
    report!(get_model_report, Kind::Model);
    list!(list_models, Kind::Model);
}

#[allow(refining_impl_trait)]
impl PredictionService for Prediction {
    remove!(delete_prediction_run, "PredictionRun");
    remove!(delete_inference_endpoint, "InferenceEndpoint");
    create!(create_prediction_run, Kind::PredictionRun);
    get!(get_prediction_run, Kind::PredictionRun);
    list!(list_prediction_runs, Kind::PredictionRun);
    watch!(watch_prediction_run, Kind::PredictionRun);
    cancel!(cancel_prediction_run, Kind::PredictionRun);
    targets!(list_prediction_run_log_targets, Kind::PredictionRun);
    logs!(stream_prediction_run_logs, Kind::PredictionRun);
    artifact_files!(list_prediction_run_files, Kind::PredictionRun);
    preview!(preview_prediction_run, Kind::PredictionRun);
    download!(download_prediction_run_file, Kind::PredictionRun);

    create!(create_inference_endpoint, Kind::InferenceEndpoint);
    update!(update_inference_endpoint, Kind::InferenceEndpoint);
    get!(get_inference_endpoint, Kind::InferenceEndpoint);
    list!(list_inference_endpoints, Kind::InferenceEndpoint);
    watch!(watch_inference_endpoint, Kind::InferenceEndpoint);
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };

    use axum::{Json, routing::get};
    use serde_json::json;

    use super::*;

    fn request(addr: std::net::SocketAddr, authorization: Option<&str>) -> String {
        let body = r#"{"namespace":"team-a","name":"run-1"}"#;
        let auth = authorization
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let wire = format!(
            "POST /prokrust.api.v1alpha1.TrainingService/GetTrainingRun HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nConnection: close\r\n{auth}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut socket = TcpStream::connect(addr).unwrap();
        socket.write_all(wire.as_bytes()).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    }

    #[tokio::test]
    async fn retired_core_connections_never_call_kubernetes() {
        use tower::ServiceExt;
        let app = router(Arc::new(Config::new("http://127.0.0.1:9".parse().unwrap())));
        for method in [
            "CreateS3Connection",
            "GetS3Connection",
            "ListS3Connections",
            "DeleteS3Connection",
            "CreateGcsConnection",
            "GetGcsConnection",
            "ListGcsConnections",
            "DeleteGcsConnection",
            "CreateBigQueryConnection",
            "GetBigQueryConnection",
            "ListBigQueryConnections",
            "DeleteBigQueryConnection",
            "CreateCatalogConnection",
            "GetCatalogConnection",
            "ListCatalogConnections",
            "DeleteCatalogConnection",
        ] {
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/prokrust.api.v1alpha1.CatalogService/{method}"))
                .header("content-type", "application/json")
                .header("authorization", "Bearer caller")
                .body(axum::body::Body::from(
                    r#"{"namespace":"team","name":"connection"}"#,
                ))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                axum::http::StatusCode::NOT_IMPLEMENTED,
                "{method}"
            );
        }
    }

    #[tokio::test]
    async fn connect_route_requires_and_forwards_caller_bearer() {
        async fn training_run(headers: axum::http::HeaderMap) -> axum::response::Response {
            if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer caller") {
                return axum::http::StatusCode::FORBIDDEN.into_response();
            }
            Json(json!({
                "apiVersion": "ml.prokrust.ai/v1beta1", "kind": "TrainingRun",
                "metadata": {"name": "run-1", "namespace": "team-a", "uid": "owner-1", "resourceVersion": "23"},
                "spec": {}, "status": {"phase": "Running"}
            })).into_response()
        }
        use axum::response::IntoResponse;

        let kube = AxumRouter::new().route(
            "/apis/ml.prokrust.ai/v1beta1/namespaces/team-a/trainingruns/run-1",
            get(training_run),
        );
        let kube_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let kube_addr = kube_listener.local_addr().unwrap();
        let kube_server =
            tokio::spawn(async move { axum::serve(kube_listener, kube).await.unwrap() });

        let config = Config::new(format!("http://{kube_addr}").parse().unwrap());
        let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        let api_server = tokio::spawn(async move {
            axum::serve(api_listener, router(Arc::new(config)))
                .await
                .unwrap()
        });

        let missing = tokio::task::spawn_blocking(move || request(api_addr, None))
            .await
            .unwrap();
        assert!(missing.starts_with("HTTP/1.1 401"), "{missing}");
        let allowed = tokio::task::spawn_blocking(move || request(api_addr, Some("caller")))
            .await
            .unwrap();
        assert!(allowed.starts_with("HTTP/1.1 200"), "{allowed}");
        assert!(allowed.contains("\"uid\":\"owner-1\""), "{allowed}");

        api_server.abort();
        kube_server.abort();
    }
}
