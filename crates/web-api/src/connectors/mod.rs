//! Installation catalog and caller-authorized connection operations.
mod profiles;
use prokrust_connector_control::registry;
mod runtime;

use std::{sync::Arc, time::Duration};

use connectrpc::{
    ConnectError, ErrorCode, RequestContext, Response, ServiceRequest, ServiceResult,
};
use k8s_openapi::api::{authentication::v1::SelfSubjectReview, core::v1::Namespace};
use kube::{
    Api, Client,
    api::{DeleteParams, ListParams, PostParams, Preconditions},
    core::DynamicObject,
};
use prokrust_api::{EnrollmentPhase, namespace_enrollment};
use serde_json::{Value, json};

use crate::{
    auth::access::CallerPrincipal,
    connect::prokrust::api::v1alpha1::ProviderCatalogService,
    kubernetes::{
        Kubernetes, check_uid, client_from_config, kube_error, project, validate_identity,
    },
    proto::prokrust::api::v1alpha1::{
        BrowseConnectorSourcesRequest, ConnectionForm, ConnectionType, ConnectorDiscoveryResponse,
        ConnectorProvider, CreateSourceConnectionRequest, DeleteResourceResponse,
        DeleteSourceConnectionRequest, GetSourceConnectionRequest, InspectConnectorSourceRequest,
        ListConnectorProvidersRequest, ListConnectorProvidersResponse,
        ListSourceConnectionsRequest, ListSourceConnectionsResponse, ProbeSourceConnectionRequest,
        Resource, SelectorForm, SourceConnectionRef, SourceSelector,
    },
};

pub(crate) use profiles::Profiles;
use registry::{ConnectionKind, Provider, Registry, SELECTOR_LIMIT, canonical};

pub(crate) struct Catalog {
    pub(crate) state: Arc<Kubernetes>,
}

#[derive(Debug)]
struct Workspace {
    name: String,
    uid: String,
    installation_uid: String,
}

impl Workspace {
    async fn get(state: &Kubernetes, name: &str, admit: bool) -> Result<Self, ConnectError> {
        validate_identity(name, "connector")?;
        let namespace_api = Api::<Namespace>::all(broker(state)?);
        let installation = &state.broker_config.default_namespace;
        let (workspace, system) =
            tokio::try_join!(namespace_api.get(name), namespace_api.get(installation),)
                .map_err(kube_error)?;
        let phase = namespace_enrollment(&workspace, installation);
        if system.metadata.deletion_timestamp.is_some()
            || phase.is_none()
            || (admit && phase != Some(EnrollmentPhase::Ready))
        {
            return Err(ConnectError::new(
                ErrorCode::PermissionDenied,
                "Workspace is not enrolled for this connector operation",
            ));
        }
        let (Some(uid), Some(installation_uid)) = (workspace.metadata.uid, system.metadata.uid)
        else {
            return Err(unavailable("Workspace enrollment identity unavailable"));
        };
        Ok(Self {
            name: name.into(),
            uid,
            installation_uid,
        })
    }
}

fn broker(state: &Kubernetes) -> Result<Client, ConnectError> {
    client_from_config(state.broker_config.clone())
        .map_err(|_| unavailable("Installation client unavailable"))
}

fn invalid(message: &'static str) -> ConnectError {
    ConnectError::new(ErrorCode::InvalidArgument, message)
}

fn unavailable(message: &'static str) -> ConnectError {
    ConnectError::new(ErrorCode::Unavailable, message)
}

fn disabled() -> ConnectError {
    ConnectError::new(
        ErrorCode::FailedPrecondition,
        "Connector provider is disabled",
    )
}

async fn principal(
    ctx: &RequestContext,
    caller: Client,
    workspace: &Workspace,
) -> Result<Value, ConnectError> {
    if let Some(p) = ctx.extensions().get::<CallerPrincipal>() {
        if p.namespace != workspace.name || p.namespace_uid != workspace.uid {
            return Err(ConnectError::new(
                ErrorCode::PermissionDenied,
                "Selected access context does not match workspace",
            ));
        }
        return Ok(json!(["oidc", p.issuer, p.subject]));
    }
    let review = Api::<SelfSubjectReview>::all(caller)
        .create(&PostParams::default(), &SelfSubjectReview::default())
        .await
        .map_err(kube_error)?;
    let Some(user) = review.status.and_then(|status| status.user_info) else {
        return Err(ConnectError::new(
            ErrorCode::Unauthenticated,
            "Caller identity unavailable",
        ));
    };
    let username = user
        .username
        .filter(|username| !username.is_empty() && username != "system:anonymous")
        .ok_or_else(|| {
            ConnectError::new(ErrorCode::Unauthenticated, "Authenticated caller required")
        })?;
    Ok(json!([
        "kubernetes",
        workspace.installation_uid,
        username,
        user.uid
    ]))
}

async fn connection_api(
    state: &Kubernetes,
    caller: Client,
    namespace: &str,
    kind: &ConnectionKind,
) -> Result<Api<DynamicObject>, ConnectError> {
    kind.api(&broker(state)?, caller, namespace).await
}

fn connection_type<'a>(
    registry: &'a Registry,
    requested: Option<&ConnectionType>,
) -> Result<(&'a Provider, &'a ConnectionKind), ConnectError> {
    let requested =
        requested.ok_or_else(|| invalid("Connection API version and kind are required"))?;
    registry.lookup(&requested.api_version, &requested.kind)
}

async fn authorized_connection(
    state: &Kubernetes,
    caller: Client,
    workspace: &Workspace,
    kind: &ConnectionKind,
    name: &str,
    uid: Option<&str>,
) -> Result<DynamicObject, ConnectError> {
    validate_identity(&workspace.name, name)?;
    let connection = connection_api(state, caller, &workspace.name, kind)
        .await?
        .get(name)
        .await
        .map_err(kube_error)?;
    if let Some(uid) = uid {
        check_uid(&connection, uid)?;
    }
    Ok(connection)
}

fn selector(provider: &Provider, input: &SourceSelector) -> Result<Value, ConnectError> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let canonical = provider.selector(&input.schema_version, &input.config_json)?;
    Ok(json!({
        "schemaVersion": input.schema_version,
        "canonicalJson": STANDARD.encode(canonical),
    }))
}

pub(crate) async fn validate_table_source(
    state: &Kubernetes,
    caller: Client,
    namespace: &str,
    spec: &Value,
) -> Result<(), ConnectError> {
    let source = &spec["source"];
    let reference = &source["connectionRef"];
    fn get<'a>(object: &'a Value, key: &str) -> Result<&'a str, ConnectError> {
        object[key].as_str().ok_or_else(|| {
            invalid("Table requires a namespaced source connection and versioned selector")
        })
    }
    let registry = state.connectors.current()?;
    let (provider, kind) =
        registry.lookup(get(reference, "apiVersion")?, get(reference, "kind")?)?;
    if !provider.enabled {
        return Err(disabled());
    }
    let workspace = Workspace::get(state, namespace, true).await?;
    authorized_connection(
        state,
        caller,
        &workspace,
        kind,
        get(reference, "name")?,
        None,
    )
    .await?;
    let selector = &source["selector"];
    let bytes = canonical(&selector["config"])?;
    provider.selector(get(selector, "schemaVersion")?, &bytes)?;
    Ok(())
}

impl Catalog {
    async fn source<'a>(
        &self,
        registry: &'a Registry,
        ctx: &RequestContext,
        namespace: &str,
        reference: Option<&SourceConnectionRef>,
    ) -> Result<(&'a Provider, Workspace, DynamicObject), ConnectError> {
        let caller = self.state.client(ctx)?;
        let reference = reference.ok_or_else(|| invalid("Connection reference is required"))?;
        if reference.uid.is_empty() {
            return Err(invalid("Current connection UID is required"));
        }
        let (provider, kind) = connection_type(registry, reference.r#type.as_option())?;
        if !provider.enabled {
            return Err(disabled());
        }
        let workspace = Workspace::get(&self.state, namespace, true).await?;
        let object = authorized_connection(
            &self.state,
            caller,
            &workspace,
            kind,
            &reference.name,
            Some(&reference.uid),
        )
        .await?;
        Ok((provider, workspace, object))
    }
}

#[allow(refining_impl_trait)]
impl ProviderCatalogService for Catalog {
    async fn list_connector_providers(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ListConnectorProvidersRequest>,
    ) -> ServiceResult<ListConnectorProvidersResponse> {
        let caller = self.state.client(&ctx)?;
        let namespace = &req.to_owned_message().namespace;
        let workspace = Workspace::get(&self.state, namespace, false).await?;
        principal(&ctx, caller, &workspace).await?;
        let providers = self
            .state
            .connectors
            .current()?
            .providers
            .iter()
            .map(|provider| ConnectorProvider {
                id: provider.id.clone(),
                release: provider.release.clone(),
                enabled: provider.enabled,
                display_name: provider.display_name.clone(),
                capabilities: provider.releases[&provider.release]
                    .capabilities
                    .iter()
                    .cloned()
                    .collect(),
                connections: provider
                    .connections
                    .iter()
                    .map(|kind| ConnectionForm {
                        r#type: ConnectionType {
                            api_version: kind.resource.api_version.clone(),
                            kind: kind.resource.kind.clone(),
                            ..Default::default()
                        }
                        .into(),
                        plural: kind.resource.plural.clone(),
                        schema_json: kind.schema.json.clone(),
                        display_name: kind.display_name.clone(),
                        ..Default::default()
                    })
                    .collect(),
                selectors: provider
                    .selectors
                    .iter()
                    .map(|s| SelectorForm {
                        schema_version: s.version.clone(),
                        default_for_new: s.default_for_new,
                        schema_json: s.schema.json.clone(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
            .collect();
        Response::ok(ListConnectorProvidersResponse {
            providers,
            ..Default::default()
        })
    }

    async fn create_source_connection(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, CreateSourceConnectionRequest>,
    ) -> ServiceResult<Resource> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        validate_identity(&req.namespace, &req.name)?;
        let registry = self.state.connectors.current()?;
        let (provider, kind) = connection_type(&registry, req.r#type.as_option())?;
        if !provider.enabled {
            return Err(disabled());
        }
        Workspace::get(&self.state, &req.namespace, true).await?;
        let api = connection_api(&self.state, caller.clone(), &req.namespace, kind).await?;
        let spec = kind.validate(&req.spec_json)?;
        if let Some(reference) = spec.get("placementTemplateRef") {
            self.state
                .placement_catalog
                .check_refs(
                    caller,
                    &req.namespace,
                    &[(
                        "spec.placementTemplateRef".into(),
                        prokrust_api::PlacementRole::ConnectorRuntime,
                        reference,
                    )],
                    self.state.workload_placement_profile,
                    false,
                )
                .await?;
        }
        let object = DynamicObject::new(&req.name, &kind.resource)
            .within(&req.namespace)
            .data(json!({"spec": spec}));
        Response::ok(project(
            api.create(&PostParams::default(), &object)
                .await
                .map_err(kube_error)?,
        )?)
    }

    async fn get_source_connection(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, GetSourceConnectionRequest>,
    ) -> ServiceResult<Resource> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let registry = self.state.connectors.current()?;
        let (_, kind) = connection_type(&registry, req.r#type.as_option())?;
        let workspace = Workspace::get(&self.state, &req.namespace, false).await?;
        let object =
            authorized_connection(&self.state, caller, &workspace, kind, &req.name, None).await?;
        Response::ok(project(object)?)
    }

    async fn list_source_connections(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ListSourceConnectionsRequest>,
    ) -> ServiceResult<ListSourceConnectionsResponse> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let registry = self.state.connectors.current()?;
        let (_, kind) = connection_type(&registry, req.r#type.as_option())?;
        Workspace::get(&self.state, &req.namespace, false).await?;
        let limit = if req.page_size == 0 {
            12
        } else {
            req.page_size
        };
        if limit > 12 || req.continue_token.len() > 4096 {
            return Err(invalid("Connection list bounds exceeded"));
        }
        let mut params = ListParams::default().limit(limit);
        if !req.continue_token.is_empty() {
            params = params.continue_token(&req.continue_token);
        }
        let list = connection_api(&self.state, caller, &req.namespace, kind)
            .await?
            .list(&params)
            .await
            .map_err(kube_error)?;
        Response::ok(ListSourceConnectionsResponse {
            connections: list
                .items
                .into_iter()
                .map(project)
                .collect::<Result<_, _>>()?,
            continue_token: list.metadata.continue_.unwrap_or_default(),
            ..Default::default()
        })
    }

    async fn delete_source_connection(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, DeleteSourceConnectionRequest>,
    ) -> ServiceResult<DeleteResourceResponse> {
        let caller = self.state.client(&ctx)?;
        let req = req.to_owned_message();
        let registry = self.state.connectors.current()?;
        let (provider, kind) = connection_type(&registry, req.r#type.as_option())?;
        if !provider.enabled {
            return Err(disabled());
        }
        validate_identity(&req.namespace, &req.name)?;
        if req.uid.is_empty() || req.resource_version.is_empty() {
            return Err(invalid("Connection UID and resource version are required"));
        }
        Workspace::get(&self.state, &req.namespace, true).await?;
        let api = connection_api(&self.state, caller, &req.namespace, kind).await?;
        let params = DeleteParams::foreground().preconditions(Preconditions {
            uid: Some(req.uid),
            resource_version: Some(req.resource_version),
        });
        api.delete(&req.name, &params).await.map_err(kube_error)?;
        Response::ok(DeleteResourceResponse {
            deletion_requested: true,
            ..Default::default()
        })
    }

    async fn probe_source_connection(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, ProbeSourceConnectionRequest>,
    ) -> ServiceResult<ConnectorDiscoveryResponse> {
        let req = req.to_owned_message();
        let registry = self.state.connectors.current()?;
        let (provider, workspace, object) = self
            .source(&registry, &ctx, &req.namespace, req.connection.as_option())
            .await?;
        let result = runtime::call(
            &self.state,
            provider,
            &workspace,
            &object,
            runtime::Discovery::Probe,
        )
        .await?;
        Response::ok(ConnectorDiscoveryResponse {
            response_json: result,
            ..Default::default()
        })
    }

    async fn browse_connector_sources(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, BrowseConnectorSourcesRequest>,
    ) -> ServiceResult<ConnectorDiscoveryResponse> {
        let req = req.to_owned_message();
        if req.page_size > 1_000 || req.page_token.len() > SELECTOR_LIMIT {
            return Err(invalid("Source browse bounds exceeded"));
        }
        let registry = self.state.connectors.current()?;
        let (provider, workspace, object) = self
            .source(&registry, &ctx, &req.namespace, req.connection.as_option())
            .await?;
        let parent = req
            .parent
            .as_option()
            .map(|input| selector(provider, input))
            .transpose()?;
        let result = runtime::call(
            &self.state,
            provider,
            &workspace,
            &object,
            runtime::Discovery::Browse {
                parent,
                page_size: if req.page_size == 0 {
                    100
                } else {
                    req.page_size
                },
                token: req.page_token,
            },
        )
        .await?;
        Response::ok(ConnectorDiscoveryResponse {
            response_json: result,
            ..Default::default()
        })
    }

    async fn inspect_connector_source(
        &self,
        ctx: RequestContext,
        req: ServiceRequest<'_, InspectConnectorSourceRequest>,
    ) -> ServiceResult<ConnectorDiscoveryResponse> {
        let req = req.to_owned_message();
        let registry = self.state.connectors.current()?;
        let (provider, workspace, object) = self
            .source(&registry, &ctx, &req.namespace, req.connection.as_option())
            .await?;
        let input = req
            .selector
            .as_option()
            .ok_or_else(|| invalid("Source selector is required"))?;
        let selector = selector(provider, input)?;
        let result = runtime::call(
            &self.state,
            provider,
            &workspace,
            &object,
            runtime::Discovery::Inspect { selector },
        )
        .await?;
        Response::ok(ConnectorDiscoveryResponse {
            response_json: result,
            ..Default::default()
        })
    }
}

const READ_DEADLINE: Duration = Duration::from_secs(30);
