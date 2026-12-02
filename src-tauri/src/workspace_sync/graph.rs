//! Preserve manual graph edits while advancing the last offered remote snapshot.
//! Content-addressed copies let older whole-file provenance participate when its
//! exact bytes are still available, without guessing who moved a node or frame.
use super::{
    hash, private_directory, private_recovery_root, read_regular, write_journaled, JournalEntry,
    MAX_EXPORT_BYTES, MAX_FILES,
};
use crate::{
    annotation_id, validate_annotations, AnnotationDocument, MAX_ANNOTATION_DOCUMENT_BYTES,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) fn is_graph(path: &str) -> bool {
    matches!(path, "layout.json" | "annotations.json")
}

fn previous_snapshot(
    root: &Path,
    name: &str,
    digest: &str,
    connection_id: &str,
) -> Result<Option<Vec<u8>>, String> {
    let path = crate::safe_child_path(
        root,
        &format!(".apex-sync-baselines/{connection_id}/{name}"),
    )?;
    if let Some(raw) = read_regular(&path, MAX_EXPORT_BYTES)? {
        if hash(&raw) == digest {
            return Ok(Some(raw));
        }
    }
    for directory in [".apex-sync-backups", ".apex-sync-conflicts"] {
        let path = crate::safe_child_path(root, &format!("{directory}/{digest}/{name}"))?;
        if let Some(raw) = read_regular(&path, MAX_EXPORT_BYTES)? {
            if hash(&raw) != digest {
                return Err("A saved graph snapshot no longer matches its recorded digest".into());
            }
            return Ok(Some(raw));
        }
    }
    Ok(None)
}

pub(super) fn save_snapshot(
    root: &Path,
    connection_id: &str,
    name: &str,
    bytes: &[u8],
    journal: &mut Vec<JournalEntry>,
) -> Result<(), String> {
    let directory = private_recovery_root(root, ".apex-sync-baselines")?;
    let connection = directory.join(connection_id);
    private_directory(&connection)?;
    let path = crate::safe_child_path(&connection, name)?;
    let old = read_regular(&path, MAX_EXPORT_BYTES)?;
    if old.as_deref() != Some(bytes) {
        write_journaled(journal, path, bytes.to_vec(), old)?;
    }
    Ok(())
}

// Keep annotation order (paint order) including manual strokes, while looking
// up each frame independently. Decode through the native types so 120 and
// 120.0, as emitted by different JSON writers, represent the same geometry.
#[derive(Default)]
struct Graph {
    values: BTreeMap<String, Value>,
    order: Vec<String>,
}

impl Graph {
    fn parse(name: &str, bytes: &[u8]) -> Option<Self> {
        if name == "layout.json" {
            let positions: BTreeMap<String, BTreeMap<String, f64>> =
                serde_json::from_slice(bytes).ok()?;
            if positions.len() > MAX_FILES {
                return None;
            }
            let mut values = BTreeMap::new();
            for (note, position) in positions {
                if position
                    .keys()
                    .any(|key| !matches!(key.as_str(), "x" | "y" | "dx" | "dy"))
                {
                    return None;
                }
                values.insert(note, serde_json::to_value(position).ok()?);
            }
            return Some(Self {
                values,
                order: Vec::new(),
            });
        }
        let annotations: AnnotationDocument = serde_json::from_slice(bytes).ok()?;
        validate_annotations(&annotations).ok()?;
        let mut order = Vec::new();
        let mut values = BTreeMap::new();
        for item in annotations.items {
            let id = annotation_id(&item).to_owned();
            order.push(id.clone());
            values.insert(id, serde_json::to_value(item).ok()?);
        }
        Some(Self { values, order })
    }

    fn serialize(&self, name: &str) -> Option<Vec<u8>> {
        let mut bytes = if name == "layout.json" {
            if self.values.len() > MAX_FILES {
                return None;
            }
            serde_json::to_vec_pretty(&self.values).ok()?
        } else {
            let items: Vec<_> = self
                .order
                .iter()
                .filter_map(|id| self.values.get(id))
                .collect();
            let bytes =
                serde_json::to_vec_pretty(&serde_json::json!({"version":1,"items":items})).ok()?;
            if bytes.len() + 1 > MAX_ANNOTATION_DOCUMENT_BYTES as usize {
                return None;
            }
            let doc: AnnotationDocument = serde_json::from_slice(&bytes).ok()?;
            validate_annotations(&doc).ok()?;
            bytes
        };
        bytes.push(b'\n');
        (bytes.len() <= MAX_EXPORT_BYTES).then_some(bytes)
    }
}

pub(super) struct Merge {
    pub(super) content: Option<Vec<u8>>,
    pub(super) conflict: bool,
}

pub(super) fn reconcile(
    root: &Path,
    connection_id: &str,
    name: &str,
    current: &[u8],
    incoming: &[u8],
    previous_digest: Option<&String>,
    incoming_digest: &str,
    local_matches_base: bool,
    retiring: &BTreeSet<String>,
    new_notes: &BTreeSet<String>,
) -> Result<Option<Merge>, String> {
    let saved;
    let base = if local_matches_base {
        Some(current)
    } else if previous_digest.is_some_and(|digest| digest == incoming_digest) {
        Some(incoming)
    } else if let Some(digest) = previous_digest {
        saved = previous_snapshot(root, name, digest, connection_id)?;
        saved.as_deref()
    } else {
        None
    };
    Ok(merge(
        name,
        current,
        incoming,
        base,
        retiring,
        previous_digest.is_some() && base.is_none(),
        new_notes,
    ))
}

fn merge(
    name: &str,
    current: &[u8],
    incoming: &[u8],
    previous: Option<&[u8]>,
    retiring: &BTreeSet<String>,
    unknown_legacy_base: bool,
    new_notes: &BTreeSet<String>,
) -> Option<Merge> {
    let mut local = Graph::parse(name, current)?;
    let remote = Graph::parse(name, incoming)?;
    let base = match previous {
        Some(bytes) => Graph::parse(name, bytes)?,
        None => Graph::default(),
    };
    let mut conflict = false;
    let mut changed = false;
    let keys: BTreeSet<_> = base.values.keys().chain(remote.values.keys()).collect();
    for key in keys {
        let old = base.values.get(key);
        let ours = local.values.get(key);
        let theirs = remote.values.get(key);
        if ours == theirs {
            continue;
        }
        // Missing remote Markdown is retained, so keep its position as well.
        if name == "layout.json" && theirs.is_none() && !retiring.contains(key) {
            continue;
        }
        if unknown_legacy_base
            && !(name == "layout.json" && ours.is_none() && new_notes.contains(key))
        {
            conflict = true;
            continue;
        }
        if ours != old {
            // A local-only move has precedence. Divergent upstream changes
            // receive a full incoming conflict copy for manual resolution.
            conflict |= theirs != old;
            continue;
        }
        if let Some(value) = theirs {
            local.values.insert(key.to_owned(), value.clone());
        } else {
            local.values.remove(key);
        }
        changed = true;
    }
    if !changed {
        return Some(Merge {
            content: None,
            conflict,
        });
    }
    let previous_ids: BTreeSet<_> = local.order.iter().cloned().collect();
    local.order.extend(
        remote
            .order
            .iter()
            .filter(|id| !previous_ids.contains(*id))
            .cloned(),
    );
    Some(Merge {
        content: Some(local.serialize(name)?),
        conflict,
    })
}
