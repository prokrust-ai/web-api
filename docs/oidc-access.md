# Browser OIDC and selected Kubernetes identity

Platform config: `PROKRUST_AUTH_CONFIG=/etc/prokrust/auth.toml`. Setting it enables OIDC and disables legacy browser token login. Explicit bearer callers remain independently authenticated by Kubernetes. Browser origin is `PROKRUST_UI_ORIGIN` (exact HTTPS origin, no trailing slash). OIDC config is required on every replica. No sticky sessions. Readiness probe must use `/readyz` (checks shared-store/config fence); liveness remains `/healthz` (process health).

```toml
revision = 1 # Increase for every trust/target/config change; never roll back this number.
installationNamespace = "prokrust-system"
redisUrlFile = "/var/run/prokrust/session/redis-url" # authenticated redis:// or rediss:// URL
# Optional exact read-only host identity inspection for AWS artifact access:
# artifactHost = { namespace = "prokrust-system", serviceAccount = "prokrust-web-api" }

[oidc.providers.ory]
issuer = "https://auth.example.test/"
clientId = "example-web-app"
clientSecretFile = "/var/run/prokrust/oidc/ory/client-secret"
scopes = ["openid", "email", "profile"]
# groupsClaim = "groups" # omitted means no groups; exact top-level claim name
claims = ["email_verified"] # explicit provider-controlled authorization claims only

# Platform-approved human targets. Never list operator, CI, execution or cloud KSAs.
[[targets]]
namespace = "demo"
serviceAccount = "research-editor"
# Optional read-only installation usage ConfigMap exception; Kubernetes RBAC still applies.
installationReports = false
installationActivation = false # enables GET of LicenseActivation/default in the installation namespace
```

The URL file must be mounted from a Secret. Installation-local Redis requires authentication, persistence, constrained network access and a dedicated key namespace. Redis HA is a separate deployment decision. Redis outage denies authenticated browser requests, including existing streams within 15 seconds. No in-process fallback.

## Browser contract

- `GET /auth/providers`: `{providers:[{id, login_url}]}`. Login URL is `/auth/login/{id}`.
- `GET /auth/login/{id}`: top-level browser navigation; redirects to provider. Authorization code, S256 PKCE, one-use state, nonce, exact configured callback. Callback is `{origin}/auth/callback/{id}`. Login requests force provider reauthentication (`prompt=login`, `max_age=0`).
- `GET /auth/callback/{id}`: consumes login transaction atomically, validates signed ID token and redirects to `/ui/`.
- `GET /auth/session`: `{identity:{provider,issuer,subject,email,groups},contexts:[{id,namespace,service_account,namespace_uid,service_account_uid,display_name}],expires_in_seconds}`. Email is string or null. Claims/tokens are never returned. Empty contexts means authenticated without product access.
- `DELETE /auth/session`: requires exact `Origin` and `X-Prokrust-CSRF: 1`; shared logout. No token-refresh endpoint: no access/refresh tokens retained after callback.
- All cookie-authenticated Connect RPCs require `Origin`, `X-Prokrust-CSRF: 1`, and `X-Prokrust-Context: <id>`. Context ID is opaque and supplied by session response. Store selected ID per tab (`sessionStorage`), never as mutable server session state. Changing context must abort old streams and clear context-scoped query/cache/page state. Never silently select another context after revocation.
- Cookie: `__Host-prokrust-session`, opaque 256-bit random ID, Secure, HttpOnly, Path=/, SameSite=Lax, one-hour absolute expiry capped by ID-token expiry. Auth endpoints are no-store. Error responses contain bounded machine codes without provider tokens.

UI restores last valid context, selects sole eligible context automatically, otherwise requests choice. Persistent combined Namespace/KSA switcher and identity email/groups use server response. Missing groups is explicit empty list.

## Binding and delegation boundary

`platform.prokrust.ai/v1beta1`, namespaced `ProkrustAccessBinding`:

```yaml
spec:
  providerRef: ory
  serviceAccountRef:
    name: research-editor
  rule: "subject == 'stable-provider-subject'"
  displayName: Research editor
```

The namespace must belong to this installation and be Ready with matching namespace UID. API reads namespace, binding and KSA fresh; no granting policy cache. Namespace owners can edit rules only for platform-listed targets. New approved target pairs require a platform config revision/rollout; enrollment and binding edits for existing target pairs are discovered without restart. API broker needs `get` namespaces; `list` ProkrustAccessBindings in target namespaces; `get` named KSAs; and `impersonate` on `serviceaccounts` with exact `resourceNames` in each target namespace. Never grant wildcard impersonation or groups/users/UID/extra impersonation. KSA recreation changes context ID. Target KSA must have only approved human permissions; ordinary binding editors must not control privileged identity RBAC or target allowlist.

All selected-client Kubernetes requests are restricted to selected namespace, including background work. The optional installation-report exception permits GET of only `prokrust-license-installation-usage` in installation namespace. It grants no Kubernetes RBAC permission itself. Optional `artifactHost` allows GET of only that installation-local ServiceAccount so existing artifact policy checks can inspect the API host identity; it never permits impersonating it. Callers also need narrow named-KSA GET RBAC. Namespace-scoped SelfSubjectAccessReview POSTs are permitted only when their body selects the active namespace and contains no non-resource review.

## Freshness and bounded CEL

Local logout, binding removal, KSA deletion/recreation and membership change deny next request. Existing response streams revalidate every 10 seconds with a 5-second overall check deadline, giving a 15-second revocation bound. Provider-config revisions are registered in Redis; stale replicas fail closed after a newer revision registers, and mismatched content at same revision fails closed. New config invalidates previous sessions. Deployment must roll out increased revision and verify old replicas are unready.

Upstream user/group revocation is bounded by session absolute expiry, at most one hour and never past ID-token expiry. This version deliberately retains no refresh token: refreshing an OAuth token would not establish fresh groups. Reauthentication obtains a new provider snapshot. IdP global logout is distinct from local application logout.

CEL implementation: `cel` 0.15.0, standard parser/interpreter. Host admits bounded authorization subset: booleans, equality/order, AND/OR/NOT, membership, `has`, field/index lookup, literal lists, and string `startsWith`/`endsWith`/`contains`, `size`. Comprehensions, arithmetic, regex, custom functions and side effects are rejected. The AST is checked against declared input types, must have boolean output, and has node/depth bounds; bounded claims and lists plus no loops give a static evaluation cost ceiling. Dynamic claim errors preserve ordinary CEL boolean/error semantics; only final boolean true grants. Invalid replacements cannot retain stale grants. Approved nested JSON and URI-shaped map keys are supported. Provider match occurs outside CEL.

Primary references: [CEL Rust](https://docs.rs/cel/0.15.0/cel/), [openidconnect](https://docs.rs/openidconnect/4.1.0/openidconnect/), [Kubernetes impersonation](https://kubernetes.io/docs/reference/access-authn-authz/user-impersonation/).

## Source verification

`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo test --workspace --all-targets --locked` are required source gates. The default suite excludes real infrastructure fixtures. Run the focused shared-store fixture explicitly against a disposable authenticated Redis with `PROKRUST_TEST_REDIS_URL` and `cargo test --locked auth:: -- --include-ignored`. It verifies shared sessions, atomic login consumption/session rotation, forced context/provider/KSA denials, shared logout and quiet-stream revocation. `auth/fixtures/test-only-rsa.pem` is a generated public test fixture, never a deployment credential.

Real-provider and Kubernetes acceptance remain required: Ory login/callback, two pods without affinity, API rollout continuity, Redis outage/recovery, precise impersonation RBAC, selected-KSA denials and public HTTPS. Unit mocks do not establish live Kubernetes impersonation semantics or Ory claim behavior. Revalidating a KSA UID before each operation limits stale selections; Kubernetes impersonation itself names the ServiceAccount, so an object deletion/recreation racing an already-authorized in-flight Kubernetes request is not an atomic UID precondition.
