//! Fetch while the editor stays responsive. Apply only a prepared export for the
//! active, explicitly opted-in local workspace after the renderer has drained writes.
use super::*;
use std::time::Instant;

const TICKET_LIFETIME: Duration = Duration::from_secs(5 * 60);

struct Pending {
    id: u64,
    created: Instant,
    root: PathBuf,
    connection: Connection,
    digest: String,
    export: Export,
}

#[derive(Default)]
struct Cache {
    sequence: u64,
    last: Option<(PathBuf, String, String)>,
    pending: Option<Pending>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    sequence: 0,
    last: None,
    pending: None,
});

pub(super) fn invalidate() {
    if let Ok(mut cache) = CACHE.lock() {
        cache.sequence += 1;
        cache.pending = None;
        cache.last = None;
    }
}

fn configured(
    config: &Path,
    active: &Path,
) -> Result<Option<(Connection, PathBuf, PathBuf)>, String> {
    if !config.exists() {
        return Ok(None);
    }
    let mut matched = None;
    for connection in read_connections(config)?
        .into_iter()
        .filter(|c| c.automatic_upkeep)
    {
        let Ok((root, notes)) = resolve_root(&connection.root_path) else {
            continue;
        };
        if notes != active {
            continue;
        }
        if matched.is_some() {
            return Err("Multiple automatic connections target this workspace".into());
        }
        validate_connection(&connection)?;
        matched = Some((connection, root, notes));
    }
    Ok(matched)
}

fn canvas_fingerprint(notes: &Path, connection: &str) -> Result<String, String> {
    let mut sha = Sha256::new();
    for file in [
        "layout.json",
        "annotations.json",
        "manifest.json",
        &format!(".apex-sync-state-{connection}.json"),
    ] {
        let bytes = read_regular(&notes.join(file), MAX_EXPORT_BYTES)?;
        sha.update([u8::from(bytes.is_some())]);
        if let Some(bytes) = bytes {
            sha.update(Sha256::digest(bytes));
        }
    }
    Ok(format!("{:x}", sha.finalize()))
}

fn bundle_digest(export: &Export) -> String {
    let mut sha = Sha256::new();
    for (path, contents) in &export.files {
        sha.update((path.len() as u64).to_le_bytes());
        sha.update(path.as_bytes());
        sha.update((contents.len() as u64).to_le_bytes());
        sha.update(contents.as_bytes());
    }
    format!("{:x}", sha.finalize())
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn prepare_workspace_upkeep(
    app: tauri::AppHandle,
    notes_path: String,
) -> Result<Option<u64>, String> {
    let config = connection_config_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some((connection, _, notes)) = configured(&config, Path::new(&notes_path))? else {
            return Ok(None);
        };
        let request = {
            let mut cache = CACHE.lock().map_err(|_| "Workspace upkeep unavailable")?;
            cache.sequence += 1;
            cache.pending = None;
            cache.sequence
        };
        let export = fetch_export(&connection)?;
        let digest = bundle_digest(&export);
        let fingerprint = canvas_fingerprint(&notes, &connection.id)?;
        let mut cache = CACHE.lock().map_err(|_| "Workspace upkeep unavailable")?;
        if cache.sequence != request
            || cache.last.as_ref() == Some(&(notes.clone(), digest.clone(), fingerprint))
        {
            return Ok(None);
        }
        cache.pending = Some(Pending {
            id: request,
            created: Instant::now(),
            root: notes,
            connection,
            digest,
            export,
        });
        Ok(Some(request))
    })
    .await
    .map_err(|_| "Workspace update check failed".to_string())?
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn apply_workspace_upkeep(
    app: tauri::AppHandle,
    notes_path: String,
    ticket: u64,
) -> Result<Option<SyncResult>, String> {
    let config = connection_config_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = SYNC_LOCK
            .try_lock()
            .map_err(|_| "Another workspace sync is already running")?;
        let Some((connection, root, notes)) = configured(&config, Path::new(&notes_path))? else {
            return Ok(None);
        };
        let pending = {
            let mut cache = CACHE.lock().map_err(|_| "Workspace upkeep unavailable")?;
            let Some(pending) = &cache.pending else {
                return Ok(None);
            };
            if pending.id != ticket
                || pending.root != notes
                || pending.connection != connection
                || pending.created.elapsed() > TICKET_LIFETIME
            {
                return Ok(None);
            }
            cache.pending.take().expect("checked while locked")
        };
        let result = apply_and_reload(root, notes.clone(), &connection, pending.export)?;
        if result.warning.is_none() {
            // A receipt-cache failure cannot invalidate a disk commit requiring UI reload.
            if let (Ok(fingerprint), Ok(mut cache)) =
                (canvas_fingerprint(&notes, &connection.id), CACHE.lock())
            {
                cache.last = Some((notes, pending.digest, fingerprint));
            }
        }
        Ok(Some(result))
    })
    .await
    .map_err(|_| "Workspace update failed".to_string())?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_a_single_opted_in_connection_may_refresh_its_own_notes_directory() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "apex-upkeep-{}-{}",
            std::process::id(),
            crate::now_ms()
        ));
        let notes = root.join("notes");
        fs::create_dir_all(&notes).unwrap();
        let config = root.join("connections.json");
        let mut entry = serde_json::json!({
            "id": "private", "rootPath": root, "exportUrl": "https://example.com/export",
            "authorization": "Bearer test"
        });
        let save = |entries: Vec<serde_json::Value>| {
            fs::write(
                &config,
                serde_json::to_vec(&serde_json::json!({
                    "version": 1, "connections": entries
                }))
                .unwrap(),
            )
            .unwrap();
            fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        };
        save(vec![entry.clone()]);
        assert!(configured(&config, &notes).unwrap().is_none());
        entry["automaticUpkeep"] = true.into();
        save(vec![entry.clone()]);
        assert!(configured(&config, &root).unwrap().is_none());
        assert_eq!(
            configured(&config, &notes).unwrap().unwrap().0.id,
            "private"
        );
        let mut second = entry.clone();
        second["id"] = "other".into();
        save(vec![entry, second]);
        assert!(configured(&config, &notes).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
