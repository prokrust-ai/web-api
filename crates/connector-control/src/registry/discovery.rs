//! Kubelet atomically exchanges each volume's `..data` symlink on projection changes.
use super::*;
use std::{fs, sync::Mutex};

#[derive(PartialEq, Eq)]
struct Revisions {
    root: PathBuf,
    namespace: String,
    mounts: BTreeMap<String, PathBuf>,
}

// Each consumer process serves one installation. Hold at most its latest catalog.
// Existing in-flight requests retain their own snapshot across a revision change.
static CURRENT: Mutex<Option<(Revisions, Arc<Registry>)>> = Mutex::new(None);

pub(super) fn snapshot(root: &Path, namespace: &str) -> Result<Arc<Registry>, ConnectError> {
    let mut cached = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let root = root.canonicalize().map_err(file_error)?;
    let mut mounts = BTreeMap::new();
    for entry in fs::read_dir(&root).map_err(file_error)? {
        let entry = entry.map_err(file_error)?;
        let slug = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("Invalid discovery mount name"))?;
        if !dns_label(&slug) || !entry.file_type().map_err(file_error)?.is_dir() {
            return Err(invalid("Invalid discovery mount directory"));
        }
        if mounts.len() == 64 {
            return Err(invalid("Too many discovery mounts"));
        }
        let revision = fs::read_link(entry.path().join("..data"))
            .map_err(|_| invalid(format!("Invalid ConfigMap projection for {slug}")))?;
        if revision.components().count() != 1
            || !matches!(revision.components().next(), Some(Component::Normal(_)))
        {
            return Err(invalid(format!("Invalid ConfigMap revision for {slug}")));
        }
        mounts.insert(slug, revision);
    }
    let revisions = Revisions {
        root,
        namespace: namespace.into(),
        mounts,
    };
    if let Some((previous, catalog)) = cached.as_ref()
        && *previous == revisions
    {
        return Ok(Arc::clone(catalog));
    }
    let catalog = Arc::new(read_catalog(&revisions)?);
    *cached = Some((revisions, Arc::clone(&catalog)));
    Ok(catalog)
}

fn read_catalog(revisions: &Revisions) -> Result<Registry, ConnectError> {
    let mut catalog = Registry::default();
    let mut kinds = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    let mut schema_bytes = 0;
    for (slug, revision) in &revisions.mounts {
        let dir = revisions.root.join(slug).join(revision);
        let provider = match read_provider(&dir, slug, &revisions.namespace) {
            Ok(Some(provider)) => provider,
            Ok(None) => continue,
            Err(error) => {
                warn(slug, &error.to_string());
                continue;
            }
        };
        for kind in &provider.connections {
            let key = (
                kind.resource.api_version.clone(),
                kind.resource.kind.clone(),
            );
            if !kinds.insert(key.clone()) {
                ambiguous.insert(key);
            }
            schema_bytes += kind.schema.json.len();
        }
        schema_bytes += provider
            .selectors
            .iter()
            .map(|s| s.schema.json.len())
            .sum::<usize>();
        if schema_bytes > MAX_CATALOG_SCHEMA_BYTES {
            return Err(invalid(
                "Installation provider catalog exceeds its aggregate schema limit",
            ));
        }
        catalog.providers.push(provider);
    }
    catalog.providers.retain(|provider| {
        let conflicts = provider.connections.iter().any(|kind| {
            ambiguous.contains(&(
                kind.resource.api_version.clone(),
                kind.resource.kind.clone(),
            ))
        });
        if conflicts {
            warn(&provider.id, "Duplicate connection kind");
        }
        !conflicts
    });
    Ok(catalog)
}

fn warn(provider: &str, reason: &str) {
    eprintln!(
        "{}",
        serde_json::json!({
            "level": "warn",
            "message": "Ignoring invalid connector registration",
            "provider": provider,
            "reason": reason.chars().take(256).collect::<String>(),
        })
    );
}

fn read_provider(
    dir: &Path,
    slug: &str,
    namespace: &str,
) -> Result<Option<Provider>, ConnectError> {
    if !fs::symlink_metadata(dir).map_err(file_error)?.is_dir() {
        return Err(invalid("Invalid ConfigMap revision directory"));
    }
    if fs::read_dir(dir).map_err(file_error)?.next().is_none() {
        return Ok(None); // An optional volume is empty when its ConfigMap is absent.
    }
    let registration = dir.join("registration.json");
    if !fs::symlink_metadata(&registration)
        .map_err(file_error)?
        .is_file()
    {
        return Err(invalid("Invalid provider registration file"));
    }
    let json = object(&read_file(&registration, SELECTOR_LIMIT)?, SELECTOR_LIMIT)?;
    let config: InstallProvider =
        serde_json::from_value(json).map_err(|_| invalid("Invalid provider registration"))?;
    if config.id.rsplit_once('/').map(|(_, name)| name) != Some(slug)
        || config.controller_namespace != namespace
    {
        return Err(invalid(
            "Registration identity differs from its mount or installation",
        ));
    }
    for pin in std::iter::once(&config.descriptor).chain(&config.compatible_descriptors) {
        if !pin
            .file
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || !dir
                .join(&pin.file)
                .canonicalize()
                .map_err(file_error)?
                .starts_with(dir)
        {
            return Err(invalid("Descriptor file escapes its provider directory"));
        }
    }
    let config = InstallConfig {
        providers: vec![config],
    };
    Ok(Registry::load(dir, config)?.providers.pop())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    fn project(
        root: &Path,
        slug: &str,
        revision: &str,
        fixture: Option<&str>,
        release: &str,
    ) -> PathBuf {
        let mount = root.join(slug);
        let dir = mount.join(revision);
        fs::create_dir_all(&dir).unwrap();
        if let Some(fixture) = fixture {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/published-providers")
                .join(fixture);
            for file in ["connection-v1.json", "selector-v1.json"] {
                fs::copy(source.join(file), dir.join(file)).unwrap();
            }
            let mut descriptor: Value =
                serde_json::from_slice(&fs::read(source.join("descriptor.json")).unwrap()).unwrap();
            descriptor["providerId"] = json!(format!("prokrust.ai/{slug}"));
            descriptor["release"] = json!(release);
            let descriptor = serde_json::to_vec(&descriptor).unwrap();
            let registration = json!({"id":format!("prokrust.ai/{slug}"), "enabled":true, "release":release,
                "descriptor":{"file":"descriptor.json","sha256":digest(&descriptor)},
                "controllerNamespace":"system","tlsProfile":"installation-ca"});
            fs::write(dir.join("descriptor.json"), descriptor).unwrap();
            fs::write(
                dir.join("registration.json"),
                serde_json::to_vec(&registration).unwrap(),
            )
            .unwrap();
        }
        symlink(revision, mount.join("..next")).unwrap();
        fs::rename(mount.join("..next"), mount.join("..data")).unwrap();
        dir
    }

    #[test]
    fn refreshes_projects_and_quarantines_invalid_or_ambiguous_providers() {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let root = std::env::temp_dir().join(format!("connector-mounts-{}", hex::encode(id)));
        project(&root, "s3", "..a", None, "");
        let read = || snapshot(&root, "system").unwrap();
        assert!(read().providers.is_empty());
        project(&root, "s3", "..b", Some("s3"), "1.0.0");
        let first = read();
        assert_eq!(first.providers[0].release, "1.0.0");
        assert!(Arc::ptr_eq(&first, &read()));
        project(&root, "s3", "..c", Some("s3"), "1.1.0");
        assert_eq!(read().providers[0].release, "1.1.0");
        assert_eq!(first.providers[0].release, "1.0.0");
        project(&root, "gcs", "..c", Some("gcs"), "1.0.0");
        assert_eq!(read().providers.len(), 2);
        let bad = project(&root, "s3", "..d", Some("s3"), "1.2.0");
        fs::write(bad.join("selector-v1.json"), b"{}").unwrap();
        assert_eq!(
            read()
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["prokrust.ai/gcs"]
        );
        project(&root, "s3", "..e", Some("s3"), "1.0.0");
        project(&root, "custom", "..f", Some("s3"), "1.0.0");
        assert_eq!(
            read()
                .providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["prokrust.ai/gcs"]
        );
        project(&root, "custom", "..g", None, "");
        let mismatch = project(&root, "s3", "..h", Some("s3"), "1.0.0");
        let file = mismatch.join("registration.json");
        let mut entry: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        entry["controllerNamespace"] = json!("other-system");
        fs::write(file, serde_json::to_vec(&entry).unwrap()).unwrap();
        assert_eq!(read().providers.len(), 1);
        project(&root, "s3", "..i", None, "");
        project(&root, "gcs", "..i", None, "");
        assert!(read().providers.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
