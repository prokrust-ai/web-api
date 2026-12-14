# Namespace setup and Table editing

## Workspace title

Set `prokrust.ai/title` on the Kubernetes Namespace to give the workspace a display name. For example, add the annotation to the namespace manifest in GitOps:

```yaml
apiVersion: v1
kind: Namespace
metadata:
  name: thelook-ecommerce
  annotations:
    prokrust.ai/title: "TheLook Ecommerce"
```

The header, browser tab, and workspace picker use the title. A missing or blank annotation falls back to the namespace name. The picker still identifies each access role separately. Kubernetes requests always use the namespace name.

## Resource titles

Use `CatalogService.SetResourceTitle` to set the same `prokrust.ai/title` annotation on a PredictionQuery, TrainingRun, TrainingStudy, Model, PredictionRun, InferenceEndpoint, Table, Graph, TableSnapshot or GraphSnapshot. It requires the caller's Kubernetes `get` and `patch` permissions. Manage Helm and Argo CD resources through their owning configuration.

Copy the UID and resource version from a fresh read. This example changes only the display title.

```json
{
  "kind": "PredictionQuery",
  "namespace": "analytics",
  "name": "value-query",
  "uid": "3001a61c-1c61-5f69-8131-1930387b24b2",
  "resourceVersion": "42",
  "title": "Event value forecast"
}
```

Supply at most 120 Unicode characters on one line after trimming whitespace. Send `"title": ""` to clear the annotation. Omitting the field fails validation. The response contains the updated resource. After a conflict, refresh the resource and check its identity before retrying. Continue to use Kubernetes names and UIDs for references, links and deletion.

## Namespace setup

Setup exposes singleton `ArtifactStore/default` and `ProkrustPolicy/default` through the caller's Kubernetes identity. Capability reviews target the exact namespace and resource; every read or mutation independently passes Kubernetes RBAC. Unknown capability results do not authorize an operation. ArtifactStore configuration is immutable. Policy updates use the original UID and resourceVersion and reject Helm/Argo-managed objects; export the reviewed manifest into the owning GitOps repository instead.

Policy defaults come from an existing caller-readable policy, or an administrator-installed immutable `ConfigMap/prokrust-policy-defaults` in the same namespace. The ConfigMap must have `prokrust.ai/policy-namespace` equal to its namespace and a `spec.json` data field containing the complete categorized policy specification (`execution.contractVersion: prokrust.policy/v3`), at most 256 KiB. No template or additional RBAC is installed automatically. A malformed optional template is withheld with repair guidance while capability and existing resource reads remain available. Without approved defaults, supply a complete reviewed policy; the API does not invent release image or lock references.

The Table Definition editor preserves the full current specification, including fields outside the guided editor. Feature-time policy is visible and editable. Saving uses the loaded UID and resourceVersion. Conflicts preserve the draft and require an explicit reload or review; replacements cannot be overwritten through a stale edit. Editing a definition does not request ingestion or training.

Table and Graph health views distinguish current diagnostics from stale status. Setup links identify missing dependencies, while resource operations remain subject to caller permissions. New setup permissions must be granted deliberately by the platform administrator.

For AWS artifact identity, set `webApi.artifactWorkloadIdentity.provider` to `IRSA` or `EKSPodIdentity` and `roleArn` to the exact expected IAM role. The platform must provide matching identity injection/association. The policy must authorize the actual API host service account and namespace for the operation and root (Artifact reads or legacy inline Source previews), and the caller must be allowed to read that exact service account. Default installations retain Secret behavior. Regional AWS STS egress is configured with `global.networkPolicy.awsAuth`; no broad destination is enabled automatically.

For STS DNS rotation, administrators may configure chart-local `awsAuth.stsNetworkCIDRs` with verified regional destination networks (IPv4 /23 or narrower; IPv6 /56 or narrower). Its default is empty. Shared `global.networkPolicy.awsAuth.stsCIDRs` continues to accept only exact /32 or /128 hosts. The selected family must match `global.networkFamily`; local/metadata and IPv4-mapped IPv6 destinations are rejected. At most eight unique destinations are admitted across both lists. Egress remains limited to AWS-auth-labeled API Pods and TCP443 when AWS auth and an API workload identity are enabled. Private STS host entries remain supported. This configuration permits destinations; it does not validate AWS publication ownership or replace fixed-host TLS validation. Verify current regional ranges separately before changing it.
