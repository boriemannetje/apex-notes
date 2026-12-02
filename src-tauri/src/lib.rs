use serde::{Deserialize, Serialize};
mod workspace_sync;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Manager;
use tauri_plugin_deep_link::DeepLinkExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoteFile {
    path: String,
    raw: String,
    signature: String,
    modified_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_ms: Option<u64>,
    byte_len: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoteFileStatus {
    path: String,
    signature: String,
    modified_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_ms: Option<u64>,
    byte_len: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    root_path: String,
    notes_path: String,
    workspace_name: String,
    notes: Vec<NoteFile>,
    positions: HashMap<String, NotePosition>,
    annotations: AnnotationDocument,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations_error: Option<String>,
    dates: DateDocument,
    #[serde(skip_serializing_if = "Option::is_none")]
    dates_error: Option<String>,
}

const DATES_VERSION: u32 = 1;
const MAX_DATE_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DATE_NOTES: usize = 20_000;
const MAX_DATE_LINES: usize = 200_000;
const MAX_DATE_LINES_PER_NOTE: usize = 100_000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct DateDocument {
    version: u32,
    notes: BTreeMap<String, NoteDates>,
}

impl Default for DateDocument {
    fn default() -> Self {
        Self {
            version: DATES_VERSION,
            notes: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct NoteDates {
    created: DateStamp,
    lines: Vec<DateLine>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct DateStamp {
    #[serde(deserialize_with = "deserialize_required_option")]
    day: Option<String>,
    estimated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct DateLine {
    anchor: String,
    #[serde(deserialize_with = "deserialize_required_option")]
    day: Option<String>,
    estimated: bool,
}

fn deserialize_required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

const ANNOTATIONS_VERSION: u32 = 1;
const MAX_ANNOTATION_ITEMS: usize = 5_000;
const MAX_STROKE_POINTS: usize = 4_096;
const MAX_TOTAL_ANNOTATION_POINTS: usize = 100_000;
const MAX_ANNOTATION_NAME_CHARS: usize = 120;
const MAX_ANNOTATION_TEXT_CHARS: usize = 20_000;
const MAX_TOTAL_ANNOTATION_TEXT_CHARS: usize = 200_000;
const MAX_ANNOTATION_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationDocument {
    version: u32,
    items: Vec<AnnotationItem>,
}

impl Default for AnnotationDocument {
    fn default() -> Self {
        Self {
            version: ANNOTATIONS_VERSION,
            items: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
enum AnnotationItem {
    Line(AnnotationLine),
    Square(AnnotationSquare),
    Rectangle(AnnotationRectangle),
    Circle(AnnotationCircle),
    Stroke(AnnotationStroke),
    Text(AnnotationText),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationLine {
    id: String,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationSquare {
    id: String,
    x: f64,
    y: f64,
    size: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationCircle {
    id: String,
    cx: f64,
    cy: f64,
    radius: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationRectangle {
    id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationStroke {
    id: String,
    points: Vec<AnnotationPoint>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationPoint {
    x: f64,
    y: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct AnnotationText {
    id: String,
    x: f64,
    y: f64,
    text: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RecentProject {
    root_path: String,
    name: String,
    last_opened_at: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteWrite {
    path: String,
    raw: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct NotePosition {
    #[serde(skip_serializing_if = "Option::is_none")]
    x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dx: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dy: Option<f64>,
}

const MAIN_PRODUCTION_DMG_URL_PREFIX: &str =
    "https://github.com/boriemannetje/apex-notes/releases/download/main-production/";
const MAIN_PRODUCTION_DMG_ASSET: &str = "apex-notes-main-macos-arm64.dmg";

#[tauri::command(rename_all = "camelCase")]
async fn read_workspace(root_path: String) -> Result<Workspace, String> {
    tauri::async_runtime::spawn_blocking(move || read_workspace_blocking(root_path))
        .await
        .map_err(to_error)?
}

fn read_workspace_blocking(root_path: String) -> Result<Workspace, String> {
    let root = require_existing_dir(root_path, "Selected path is not a folder")?;

    let notes = root.join("notes");
    reject_symlink(&notes, "Notes folder cannot be a symlink").map_err(to_error)?;
    let notes_root = if notes.is_dir() { notes } else { root.clone() };
    workspace_from_paths(root, notes_root)
}

#[tauri::command(rename_all = "camelCase")]
async fn list_note_files(notes_path: String) -> Result<Vec<NoteFileStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || list_note_files_blocking(notes_path))
        .await
        .map_err(to_error)?
}

fn list_note_files_blocking(notes_path: String) -> Result<Vec<NoteFileStatus>, String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;

    let mut statuses = Vec::new();
    collect_note_statuses(&notes_root, &notes_root, &mut statuses).map_err(to_error)?;
    statuses.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(statuses)
}

#[tauri::command(rename_all = "camelCase")]
async fn read_notes(notes_path: String, paths: Vec<String>) -> Result<Vec<NoteFile>, String> {
    tauri::async_runtime::spawn_blocking(move || read_notes_blocking(notes_path, paths))
        .await
        .map_err(to_error)?
}

fn read_notes_blocking(notes_path: String, paths: Vec<String>) -> Result<Vec<NoteFile>, String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;

    let mut notes = Vec::with_capacity(paths.len());
    for path in paths {
        if !is_markdown_path(Path::new(&path)) {
            return Err(format!("Only Markdown notes can be read: {}", path));
        }

        let file_path = safe_child_path(&notes_root, &path)?;
        let metadata = fs::metadata(&file_path).map_err(to_error)?;
        if !metadata.is_file() {
            return Err(format!("Note does not exist: {}", path));
        }

        notes.push(read_note_file(path, &file_path, &metadata).map_err(to_error)?);
    }

    notes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(notes)
}

#[tauri::command(rename_all = "camelCase")]
async fn create_workspace(parent_path: String, folder_name: String) -> Result<Workspace, String> {
    tauri::async_runtime::spawn_blocking(move || {
        create_workspace_blocking(parent_path, folder_name)
    })
    .await
    .map_err(to_error)?
}

fn create_workspace_blocking(
    parent_path: String,
    folder_name: String,
) -> Result<Workspace, String> {
    let parent = require_existing_dir(parent_path, "Parent path is not a folder")?;

    let folder_name = slugify(&folder_name).unwrap_or_else(|| "apex-notes".into());
    let root = unique_directory(&parent, &folder_name)?;
    let notes_root = root.join("notes");
    fs::create_dir_all(&notes_root).map_err(to_error)?;

    write_layout_file(&notes_root, &HashMap::new()).map_err(to_error)?;
    write_manifest_file(&notes_root, &[]).map_err(to_error)?;
    workspace_from_paths(root, notes_root)
}

#[tauri::command(rename_all = "camelCase")]
fn default_project_location(app: tauri::AppHandle) -> Result<String, String> {
    let path = app
        .path()
        .document_dir()
        .or_else(|_| app.path().home_dir())
        .map_err(to_error)?;
    let path = path.canonicalize().unwrap_or(path);
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command(rename_all = "camelCase")]
async fn rename_workspace(root_path: String, folder_name: String) -> Result<Workspace, String> {
    tauri::async_runtime::spawn_blocking(move || rename_workspace_blocking(root_path, folder_name))
        .await
        .map_err(to_error)?
}

fn rename_workspace_blocking(root_path: String, folder_name: String) -> Result<Workspace, String> {
    let root = require_existing_dir(root_path, "Selected path is not a folder")?;
    let requested_name = slugify(&folder_name).ok_or("Folder name cannot be empty")?;
    let current_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Cannot rename this folder")?;

    if requested_name == current_name {
        return read_workspace_blocking(root.to_string_lossy().into_owned());
    }

    let parent = root.parent().ok_or("Cannot rename this folder")?;
    let target = parent.join(&requested_name);
    if target.exists() {
        return Err("A folder with that name already exists".into());
    }

    fs::rename(&root, &target).map_err(to_error)?;
    let notes = target.join("notes");
    reject_symlink(&notes, "Notes folder cannot be a symlink").map_err(to_error)?;
    let notes_root = if notes.is_dir() {
        notes
    } else {
        target.clone()
    };
    workspace_from_paths(target, notes_root)
}

#[tauri::command(rename_all = "camelCase")]
async fn write_note(notes_path: String, path: String, raw: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || write_note_blocking(notes_path, path, raw))
        .await
        .map_err(to_error)?
}

fn write_note_blocking(notes_path: String, path: String, raw: String) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let file_path = safe_markdown_child_path(&notes_root, &path)?;
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent).map_err(to_error)?;
    }
    write_if_changed(&file_path, &raw).map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn create_note(notes_path: String, path: String, raw: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || create_note_blocking(notes_path, path, raw))
        .await
        .map_err(to_error)?
}

fn create_note_blocking(notes_path: String, path: String, raw: String) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let file_path = safe_markdown_child_path(&notes_root, &path)?;
    if file_path.exists() {
        return Err("Note already exists".into());
    }
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent).map_err(to_error)?;
    }
    fs::write(file_path, raw).map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn create_notes(notes_path: String, notes: Vec<NoteWrite>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || create_notes_blocking(notes_path, notes))
        .await
        .map_err(to_error)?
}

fn create_notes_blocking(notes_path: String, notes: Vec<NoteWrite>) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let mut targets = Vec::with_capacity(notes.len());

    for note in notes {
        let file_path = safe_markdown_child_path(&notes_root, &note.path)?;
        if file_path.exists() {
            return Err(format!("Note already exists: {}", note.path));
        }
        targets.push((file_path, note.raw));
    }

    for (file_path, raw) in targets {
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).map_err(to_error)?;
        }
        fs::write(file_path, raw).map_err(to_error)?;
    }

    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
async fn write_manifest(notes_path: String, paths: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || write_manifest_blocking(notes_path, paths))
        .await
        .map_err(to_error)?
}

fn write_manifest_blocking(notes_path: String, paths: Vec<String>) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    for path in &paths {
        if !is_markdown_path(Path::new(path)) {
            return Err(format!(
                "Only Markdown notes can be listed in the manifest: {}",
                path
            ));
        }
        safe_markdown_child_path(&notes_root, path)?;
    }
    write_manifest_file(&notes_root, &paths).map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn write_layout_patch(
    notes_path: String,
    updates: HashMap<String, Option<NotePosition>>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || write_layout_patch_blocking(notes_path, updates))
        .await
        .map_err(to_error)?
}

fn write_layout_patch_blocking(
    notes_path: String,
    updates: HashMap<String, Option<NotePosition>>,
) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let mut positions = read_layout_file(&notes_root).map_err(to_error)?;

    for (path, position) in updates {
        safe_markdown_child_path(&notes_root, &path)?;
        if let Some(position) = position {
            positions.insert(path, position);
        } else {
            positions.remove(&path);
        }
    }

    write_layout_file(&notes_root, &positions).map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn write_annotations(
    notes_path: String,
    annotations: AnnotationDocument,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        write_annotations_blocking(notes_path, annotations)
    })
    .await
    .map_err(to_error)?
}

fn write_annotations_blocking(
    notes_path: String,
    annotations: AnnotationDocument,
) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let path = annotations_path(&notes_root);
    reject_symlink(&path, "Annotations file cannot be a symlink").map_err(to_error)?;

    // Never replace a sidecar that the app could not safely understand.
    if path.exists() {
        read_annotations_file(&notes_root)?;
    }

    let raw = serde_json::to_string(&annotations).map_err(to_error)?;
    if raw.len() as u64 > MAX_ANNOTATION_DOCUMENT_BYTES {
        return Err(format!(
            "annotations.json exceeds the {} byte limit",
            MAX_ANNOTATION_DOCUMENT_BYTES
        ));
    }
    validate_annotations(&annotations)?;
    write_if_changed(&path, &raw).map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn write_dates(notes_path: String, dates: DateDocument) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || write_dates_blocking(notes_path, dates))
        .await
        .map_err(to_error)?
}

fn write_dates_blocking(notes_path: String, dates: DateDocument) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    validate_dates(&dates)?;
    let raw = serde_json::to_vec(&dates).map_err(to_error)?;
    if raw.len() as u64 > MAX_DATE_DOCUMENT_BYTES {
        return Err(format!(
            "dates.json exceeds the {} byte limit",
            MAX_DATE_DOCUMENT_BYTES
        ));
    }

    // Never replace a sidecar that the app could not safely understand.
    // The exact bounded bytes that pass validation are also the bytes used by
    // atomic_write_file's compare-and-replace guard. Do not re-read the path
    // after validation: it may have changed to corrupt or newer metadata.
    let expected_existing = match read_dates_snapshot(&notes_root)? {
        Some(existing) => {
            parse_dates_snapshot(&existing)?;
            if existing == raw {
                return Ok(());
            }
            Some(existing)
        }
        None => None,
    };

    let path = dates_path(&notes_root);
    atomic_write_file(
        &path,
        &raw,
        expected_existing.as_deref(),
        MAX_DATE_DOCUMENT_BYTES,
    )
    .map_err(to_error)
}

#[tauri::command(rename_all = "camelCase")]
async fn trash_notes(notes_path: String, paths: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || trash_notes_blocking(notes_path, paths))
        .await
        .map_err(to_error)?
}

fn trash_notes_blocking(notes_path: String, paths: Vec<String>) -> Result<(), String> {
    let notes_root = require_existing_dir(notes_path, "Notes path is not a folder")?;
    let mut files = Vec::with_capacity(paths.len());

    for path in paths {
        let file_path = safe_markdown_child_path(&notes_root, &path)?;
        if !file_path.is_file() {
            return Err(format!("Note does not exist: {}", path));
        }
        files.push(file_path);
    }

    for file_path in files {
        trash::delete(file_path).map_err(to_error)?;
    }

    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
fn read_recent_projects(app: tauri::AppHandle) -> Result<Vec<RecentProject>, String> {
    let path = recent_projects_path(&app)?;
    read_recent_projects_file(&path)
}

#[tauri::command(rename_all = "camelCase")]
fn remember_recent_project(
    app: tauri::AppHandle,
    root_path: String,
    name: String,
) -> Result<Vec<RecentProject>, String> {
    let root = require_existing_dir(root_path, "Recent project path is not a folder")?;
    let root_path = root.to_string_lossy().into_owned();
    let name = if name.trim().is_empty() {
        workspace_display_name(&root_path)
    } else {
        name.trim().to_string()
    };

    let path = recent_projects_path(&app)?;
    let mut projects = read_recent_projects_file(&path)?;
    projects.retain(|project| project.root_path != root_path);
    projects.push(RecentProject {
        root_path,
        name,
        last_opened_at: now_ms(),
    });

    let projects = normalize_recent_projects(projects);
    write_recent_projects_file(&path, &projects)?;
    Ok(projects)
}

#[tauri::command(rename_all = "camelCase")]
fn forget_recent_project(
    app: tauri::AppHandle,
    root_path: String,
) -> Result<Vec<RecentProject>, String> {
    let path = recent_projects_path(&app)?;
    let mut projects = read_recent_projects_file(&path)?;
    projects.retain(|project| project.root_path != root_path);
    write_recent_projects_file(&path, &projects)?;
    Ok(projects)
}

#[tauri::command(rename_all = "camelCase")]
async fn install_app_update(
    _app: tauri::AppHandle,
    release_commit: String,
) -> Result<(), String> {
    validate_release_commit(&release_commit)?;

    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            spawn_macos_update_installer(release_commit)
        })
        .await
        .map_err(to_error)??;
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err("Automatic app updates are currently available for macOS builds only".into())
    }
}

fn main_production_dmg_url() -> String {
    format!("{}{}", MAIN_PRODUCTION_DMG_URL_PREFIX, MAIN_PRODUCTION_DMG_ASSET)
}

fn validate_release_commit(commit: &str) -> Result<(), String> {
    let trimmed = commit.trim();
    if (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err("Update release commit is invalid".into())
}

#[cfg(target_os = "macos")]
fn spawn_macos_update_installer(release_commit: String) -> Result<(), String> {
    let temp_dir = std::env::temp_dir().join(format!(
        "apex-notes-update-{}-{}",
        std::process::id(),
        release_commit
    ));
    fs::create_dir_all(&temp_dir).map_err(to_error)?;
    let script_path = temp_dir.join("install-update.zsh");
    fs::write(&script_path, macos_update_script()).map_err(to_error)?;

    Command::new("/bin/zsh")
        .arg(&script_path)
        .arg(main_production_dmg_url())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(to_error)?;

    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_update_script() -> &'static str {
    r#"#!/bin/zsh
set -euo pipefail

download_url="$1"
tmp="$(cd "$(dirname "$0")" && pwd)"
mount="$tmp/mount"

cleanup() {
  hdiutil detach "$mount" >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT

mkdir -p "$mount"
curl -fL --retry 3 -o "$tmp/apex-notes.dmg" "$download_url"
hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$tmp/apex-notes.dmg" >/dev/null
codesign --verify --deep --strict "$mount/Apex Notes.app"

osascript -e 'tell application id "app.apex.notes" to quit' >/dev/null 2>&1 || true
sleep 1

rm -rf "/Applications/Apex Notes.app"
ditto "$mount/Apex Notes.app" "/Applications/Apex Notes.app"
codesign --verify --deep --strict "/Applications/Apex Notes.app"
open -n "/Applications/Apex Notes.app"
"#
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |_event| {
                if let Some(window) = handle.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            read_workspace,
            workspace_sync::sync_workspace,
            workspace_sync::upkeep::prepare_workspace_upkeep,
            workspace_sync::upkeep::apply_workspace_upkeep,
            list_note_files,
            read_notes,
            create_workspace,
            default_project_location,
            rename_workspace,
            write_note,
            create_note,
            create_notes,
            write_manifest,
            write_layout_patch,
            write_annotations,
            write_dates,
            trash_notes,
            read_recent_projects,
            remember_recent_project,
            forget_recent_project,
            install_app_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tauri application");
}

fn recent_projects_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_local_data_dir().map_err(to_error)?;
    fs::create_dir_all(&dir).map_err(to_error)?;
    Ok(dir.join("recent-projects.json"))
}

fn read_recent_projects_file(path: &Path) -> Result<Vec<RecentProject>, String> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let projects = serde_json::from_str(&raw).unwrap_or_default();
            Ok(normalize_recent_projects(projects))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(to_error(err)),
    }
}

fn write_recent_projects_file(path: &Path, projects: &[RecentProject]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(to_error)?;
    }
    let raw = format!(
        "{}\n",
        serde_json::to_string_pretty(&normalize_recent_projects(projects.to_vec()))
            .map_err(to_error)?
    );
    write_if_changed(path, &raw).map_err(to_error)
}

fn normalize_recent_projects(mut projects: Vec<RecentProject>) -> Vec<RecentProject> {
    for project in &mut projects {
        project.root_path = project.root_path.trim().to_string();
        project.name = project.name.trim().to_string();
        if project.name.is_empty() {
            project.name = workspace_display_name(&project.root_path);
        }
    }

    projects.retain(|project| !project.root_path.is_empty());
    projects.sort_by(|a, b| b.last_opened_at.cmp(&a.last_opened_at));

    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(projects.len().min(8));
    for project in projects {
        if seen.insert(project.root_path.clone()) {
            normalized.push(project);
        }
        if normalized.len() == 8 {
            break;
        }
    }
    normalized
}

fn workspace_display_name(root_path: &str) -> String {
    Path::new(root_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Folder")
        .to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn workspace_from_paths(root: PathBuf, notes_root: PathBuf) -> Result<Workspace, String> {
    let root = root.canonicalize().map_err(to_error)?;
    let notes_root = notes_root.canonicalize().map_err(to_error)?;
    let mut notes = Vec::new();
    collect_notes(&notes_root, &notes_root, &mut notes).map_err(to_error)?;
    notes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    ensure_workspace_metadata(&notes_root, &notes).map_err(to_error)?;
    let positions = read_layout_file(&notes_root).map_err(to_error)?;
    let (annotations, annotations_error) = match read_annotations_file(&notes_root) {
        Ok(annotations) => (annotations, None),
        Err(error) => (AnnotationDocument::default(), Some(error)),
    };
    let (dates, dates_error) = match read_dates_file(&notes_root) {
        Ok(dates) => (dates, None),
        Err(error) => (DateDocument::default(), Some(error)),
    };

    let workspace_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Folder")
        .to_string();

    Ok(Workspace {
        root_path: root.to_string_lossy().into_owned(),
        notes_path: notes_root.to_string_lossy().into_owned(),
        workspace_name,
        positions,
        annotations,
        annotations_error,
        dates,
        dates_error,
        notes,
    })
}

fn dates_path(notes_root: &Path) -> PathBuf {
    notes_root.join("dates.json")
}

fn read_dates_file(notes_root: &Path) -> Result<DateDocument, String> {
    match read_dates_snapshot(notes_root)? {
        Some(raw) => parse_dates_snapshot(&raw),
        None => Ok(DateDocument::default()),
    }
}

fn read_dates_snapshot(notes_root: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = dates_path(notes_root);
    reject_symlink(&path, "Dates file cannot be a symlink").map_err(to_error)?;
    read_bounded_file(&path, MAX_DATE_DOCUMENT_BYTES, "dates.json")
        .map_err(|error| format!("Could not read dates.json: {}", error))
}

fn read_bounded_file(path: &Path, max_bytes: u64, label: &str) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a regular file", label),
            ));
        }
        Ok(metadata) if metadata.len() > max_bytes => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} exceeds the {} byte limit", label, max_bytes),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", label),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} exceeds the {} byte limit", label, max_bytes),
        ));
    }

    // The descriptor may outgrow the metadata snapshot. Bound the actual read
    // as well so a concurrent append cannot force an unbounded allocation.
    let mut raw = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} exceeds the {} byte limit", label, max_bytes),
        ));
    }
    Ok(Some(raw))
}

fn parse_dates_snapshot(raw: &[u8]) -> Result<DateDocument, String> {
    if raw.len() as u64 > MAX_DATE_DOCUMENT_BYTES {
        return Err(format!(
            "dates.json exceeds the {} byte limit",
            MAX_DATE_DOCUMENT_BYTES
        ));
    }
    let dates: DateDocument =
        serde_json::from_slice(raw).map_err(|error| format!("dates.json is invalid: {}", error))?;
    validate_dates(&dates)?;
    Ok(dates)
}

fn validate_dates(dates: &DateDocument) -> Result<(), String> {
    if dates.version != DATES_VERSION {
        return Err(format!(
            "dates.json version {} is not supported (expected version {})",
            dates.version, DATES_VERSION
        ));
    }
    if dates.notes.len() > MAX_DATE_NOTES {
        return Err(format!(
            "dates.json contains more than {} notes",
            MAX_DATE_NOTES
        ));
    }

    let mut total_lines = 0usize;
    for (path, note) in &dates.notes {
        validate_date_note_path(path)?;
        validate_day(note.created.day.as_deref())?;
        if note.lines.len() > MAX_DATE_LINES_PER_NOTE {
            return Err(format!(
                "dates.json contains more than {} lines for {}",
                MAX_DATE_LINES_PER_NOTE, path
            ));
        }
        total_lines = total_lines
            .checked_add(note.lines.len())
            .ok_or("Date line count overflow")?;
        if total_lines > MAX_DATE_LINES {
            return Err(format!(
                "dates.json contains more than {} total lines",
                MAX_DATE_LINES
            ));
        }

        for line in &note.lines {
            if line.anchor.len() != 32
                || !line
                    .anchor
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(format!(
                    "dates.json contains an invalid line anchor for {}",
                    path
                ));
            }
            validate_day(line.day.as_deref())?;
        }
    }

    let serialized_size = serde_json::to_vec(dates).map_err(to_error)?.len() as u64;
    if serialized_size > MAX_DATE_DOCUMENT_BYTES {
        return Err(format!(
            "dates.json exceeds the {} byte limit",
            MAX_DATE_DOCUMENT_BYTES
        ));
    }
    Ok(())
}

fn validate_date_note_path(path: &str) -> Result<(), String> {
    let parsed = Path::new(path);
    if path.is_empty()
        || path.contains('\\')
        || path.contains('\0')
        || !is_markdown_path(parsed)
        || path_to_frontend(parsed) != path
        || parsed
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!(
            "dates.json contains an invalid Markdown note path: {}",
            path
        ));
    }
    Ok(())
}

fn validate_day(day: Option<&str>) -> Result<(), String> {
    let Some(day) = day else {
        return Ok(());
    };
    let bytes = day.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..].iter().all(u8::is_ascii_digit)
    {
        return Err(format!(
            "dates.json contains an invalid calendar day: {}",
            day
        ));
    }

    let year = day[..4].parse::<u32>().map_err(to_error)?;
    let month = day[5..7].parse::<u32>().map_err(to_error)?;
    let date = day[8..].parse::<u32>().map_err(to_error)?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let max_date = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if year == 0 || date == 0 || date > max_date {
        return Err(format!(
            "dates.json contains an invalid calendar day: {}",
            day
        ));
    }
    Ok(())
}

fn annotations_path(notes_root: &Path) -> PathBuf {
    notes_root.join("annotations.json")
}

fn read_annotations_file(notes_root: &Path) -> Result<AnnotationDocument, String> {
    let path = annotations_path(notes_root);
    reject_symlink(&path, "Annotations file cannot be a symlink").map_err(to_error)?;
    match fs::metadata(&path) {
        Ok(metadata) if metadata.len() > MAX_ANNOTATION_DOCUMENT_BYTES => {
            return Err(format!(
                "annotations.json exceeds the {} byte limit",
                MAX_ANNOTATION_DOCUMENT_BYTES
            ))
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AnnotationDocument::default())
        }
        Err(error) => return Err(format!("Could not inspect annotations.json: {}", error)),
    }
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) => return Err(format!("Could not read annotations.json: {}", error)),
    };
    let annotations: AnnotationDocument = serde_json::from_str(&raw)
        .map_err(|error| format!("annotations.json is invalid: {}", error))?;
    validate_annotations(&annotations)?;
    Ok(annotations)
}

fn validate_annotations(annotations: &AnnotationDocument) -> Result<(), String> {
    if annotations.version != ANNOTATIONS_VERSION {
        return Err(format!(
            "annotations.json version {} is not supported (expected version {})",
            annotations.version, ANNOTATIONS_VERSION
        ));
    }
    if annotations.items.len() > MAX_ANNOTATION_ITEMS {
        return Err(format!(
            "annotations.json contains more than {} items",
            MAX_ANNOTATION_ITEMS
        ));
    }
    let serialized_size = serde_json::to_vec(annotations).map_err(to_error)?.len() as u64;
    if serialized_size > MAX_ANNOTATION_DOCUMENT_BYTES {
        return Err(format!(
            "annotations.json exceeds the {} byte limit",
            MAX_ANNOTATION_DOCUMENT_BYTES
        ));
    }

    let mut ids = HashSet::with_capacity(annotations.items.len());
    let mut total_points = 0usize;
    let mut total_text_chars = 0usize;
    for item in &annotations.items {
        let id = annotation_id(item);
        if id.trim().is_empty() {
            return Err("Annotation IDs cannot be empty".into());
        }
        if !ids.insert(id) {
            return Err(format!("Duplicate annotation ID: {}", id));
        }

        match item {
            AnnotationItem::Line(line) => {
                validate_finite(&[line.x1, line.y1, line.x2, line.y2])?;
                if line.x1 == line.x2 && line.y1 == line.y2 {
                    return Err(format!("Line annotation {} has no length", line.id));
                }
                validate_name(line.name.as_deref())?;
                total_text_chars = add_annotation_text_chars(
                    total_text_chars,
                    line.name.as_deref().unwrap_or(""),
                )?;
            }
            AnnotationItem::Square(square) => {
                validate_finite(&[square.x, square.y, square.size])?;
                if square.size <= 0.0 {
                    return Err(format!(
                        "Square annotation {} has an invalid size",
                        square.id
                    ));
                }
                validate_name(square.name.as_deref())?;
                total_text_chars = add_annotation_text_chars(
                    total_text_chars,
                    square.name.as_deref().unwrap_or(""),
                )?;
            }
            AnnotationItem::Circle(circle) => {
                validate_finite(&[circle.cx, circle.cy, circle.radius])?;
                if circle.radius <= 0.0 {
                    return Err(format!(
                        "Circle annotation {} has an invalid radius",
                        circle.id
                    ));
                }
                validate_name(circle.name.as_deref())?;
                total_text_chars = add_annotation_text_chars(
                    total_text_chars,
                    circle.name.as_deref().unwrap_or(""),
                )?;
            }
            AnnotationItem::Rectangle(rectangle) => {
                validate_finite(&[
                    rectangle.x,
                    rectangle.y,
                    rectangle.width,
                    rectangle.height,
                ])?;
                if rectangle.width <= 0.0 || rectangle.height <= 0.0 {
                    return Err(format!(
                        "Rectangle annotation {} has invalid dimensions",
                        rectangle.id
                    ));
                }
                validate_name(rectangle.name.as_deref())?;
                total_text_chars = add_annotation_text_chars(
                    total_text_chars,
                    rectangle.name.as_deref().unwrap_or(""),
                )?;
            }
            AnnotationItem::Stroke(stroke) => {
                if stroke.points.len() < 2 {
                    return Err(format!(
                        "Stroke annotation {} must contain at least two points",
                        stroke.id
                    ));
                }
                if stroke.points.len() > MAX_STROKE_POINTS {
                    return Err(format!(
                        "Stroke annotation {} contains more than {} points",
                        stroke.id, MAX_STROKE_POINTS
                    ));
                }
                total_points = total_points
                    .checked_add(stroke.points.len())
                    .ok_or("Annotation point count overflow")?;
                if total_points > MAX_TOTAL_ANNOTATION_POINTS {
                    return Err(format!(
                        "annotations.json contains more than {} stroke points",
                        MAX_TOTAL_ANNOTATION_POINTS
                    ));
                }
                for point in &stroke.points {
                    validate_finite(&[point.x, point.y])?;
                }
                if stroke
                    .points
                    .iter()
                    .skip(1)
                    .all(|point| point == &stroke.points[0])
                {
                    return Err(format!("Stroke annotation {} has no length", stroke.id));
                }
            }
            AnnotationItem::Text(text) => {
                validate_finite(&[text.x, text.y])?;
                if text.text.chars().count() > MAX_ANNOTATION_TEXT_CHARS {
                    return Err(format!(
                        "Text annotation {} exceeds {} characters",
                        text.id, MAX_ANNOTATION_TEXT_CHARS
                    ));
                }
                total_text_chars = add_annotation_text_chars(total_text_chars, &text.text)?;
            }
        }
    }
    Ok(())
}

fn add_annotation_text_chars(current: usize, value: &str) -> Result<usize, String> {
    let total = current
        .checked_add(value.chars().count())
        .ok_or("Annotation text count overflow")?;
    if total > MAX_TOTAL_ANNOTATION_TEXT_CHARS {
        return Err(format!(
            "annotations.json contains more than {} text characters",
            MAX_TOTAL_ANNOTATION_TEXT_CHARS
        ));
    }
    Ok(total)
}

fn annotation_id(item: &AnnotationItem) -> &str {
    match item {
        AnnotationItem::Line(item) => &item.id,
        AnnotationItem::Square(item) => &item.id,
        AnnotationItem::Rectangle(item) => &item.id,
        AnnotationItem::Circle(item) => &item.id,
        AnnotationItem::Stroke(item) => &item.id,
        AnnotationItem::Text(item) => &item.id,
    }
}

fn validate_name(name: Option<&str>) -> Result<(), String> {
    if name
        .map(|name| name.chars().count() > MAX_ANNOTATION_NAME_CHARS)
        .unwrap_or(false)
    {
        return Err(format!(
            "Annotation names cannot exceed {} characters",
            MAX_ANNOTATION_NAME_CHARS
        ));
    }
    Ok(())
}

fn validate_finite(values: &[f64]) -> Result<(), String> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err("Annotation geometry must contain only finite numbers".into())
    }
}

fn collect_notes(base: &Path, current: &Path, notes: &mut Vec<NoteFile>) -> std::io::Result<()> {
    walk_markdown_files(base, current, &mut |relative, path, metadata| {
        notes.push(read_note_file(path_to_frontend(relative), path, metadata)?);
        Ok(())
    })
}

fn collect_note_statuses(
    base: &Path,
    current: &Path,
    statuses: &mut Vec<NoteFileStatus>,
) -> std::io::Result<()> {
    walk_markdown_files(base, current, &mut |relative, _path, metadata| {
        statuses.push(NoteFileStatus {
            path: path_to_frontend(relative),
            signature: file_signature(metadata),
            modified_ms: file_modified_ms(metadata),
            created_ms: file_created_ms(metadata),
            byte_len: metadata.len(),
        });
        Ok(())
    })
}

fn walk_markdown_files<F>(base: &Path, current: &Path, visit: &mut F) -> std::io::Result<()>
where
    F: FnMut(&Path, &Path, &fs::Metadata) -> std::io::Result<()>,
{
    if !current.is_dir() {
        return Ok(());
    }

    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }

        if file_type.is_symlink() {
            continue;
        }

        if file_type.is_dir() {
            walk_markdown_files(base, &path, visit)?;
            continue;
        }

        if !file_type.is_file() || !is_markdown_path(&path) {
            continue;
        }

        let metadata = entry.metadata()?;
        let relative = path.strip_prefix(base).unwrap_or(&path);
        visit(relative, &path, &metadata)?;
    }

    Ok(())
}

fn read_note_file(
    path: String,
    file_path: &Path,
    metadata: &fs::Metadata,
) -> std::io::Result<NoteFile> {
    Ok(NoteFile {
        path,
        raw: fs::read_to_string(file_path)?,
        signature: file_signature(metadata),
        modified_ms: file_modified_ms(metadata),
        created_ms: file_created_ms(metadata),
        byte_len: metadata.len(),
    })
}

fn file_signature(metadata: &fs::Metadata) -> String {
    let (seconds, nanos) = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
        .unwrap_or((0, 0));
    format!("{}:{}:{}", seconds, nanos, metadata.len())
}

fn file_modified_ms(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn file_created_ms(metadata: &fs::Metadata) -> Option<u64> {
    metadata
        .created()
        .ok()
        .and_then(|created| created.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

fn unique_directory(parent: &Path, requested_name: &str) -> Result<PathBuf, String> {
    for index in 0..1000 {
        let name = if index == 0 {
            requested_name.to_string()
        } else {
            format!("{}-{}", requested_name, index + 1)
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            fs::create_dir(&candidate).map_err(to_error)?;
            return Ok(candidate);
        }
    }

    Err("Could not find an available folder name".into())
}

fn safe_child_path(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let base = base.canonicalize().map_err(to_error)?;
    let mut path = base.clone();
    let mut components = Path::new(relative).components().peekable();

    if components.peek().is_none() {
        return Err("Invalid note path".into());
    }

    while let Some(component) = components.next() {
        match component {
            Component::Normal(part) => path.push(part),
            _ => return Err("Invalid note path".into()),
        }

        reject_symlink(&path, "Note path cannot include symlinks").map_err(to_error)?;
        if components.peek().is_some() {
            match fs::metadata(&path) {
                Ok(metadata) if !metadata.is_dir() => {
                    return Err("Note path parent is not a folder".into());
                }
                Ok(_) => {
                    let resolved = path.canonicalize().map_err(to_error)?;
                    if !resolved.starts_with(&base) {
                        return Err("Note path must stay inside the notes folder".into());
                    }
                    path = resolved;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(to_error(err)),
            }
        }
    }

    if path.exists() {
        let resolved = path.canonicalize().map_err(to_error)?;
        if !resolved.starts_with(&base) {
            return Err("Note path must stay inside the notes folder".into());
        }
    }

    Ok(path)
}

fn safe_markdown_child_path(base: &Path, relative: &str) -> Result<PathBuf, String> {
    if !is_markdown_path(Path::new(relative)) {
        return Err(format!(
            "Only Markdown note paths are allowed: {}",
            relative
        ));
    }
    safe_child_path(base, relative)
}

fn require_existing_dir(path: String, message: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if !path.is_dir() {
        return Err(message.into());
    }
    path.canonicalize().map_err(to_error)
}

fn write_manifest_file(notes_root: &Path, paths: &[String]) -> std::io::Result<()> {
    fs::create_dir_all(notes_root)?;
    let raw = format!(
        "{}\n",
        serde_json::to_string_pretty(paths).map_err(std::io::Error::other)?
    );
    write_if_changed(&notes_root.join("manifest.json"), &raw)
}

fn read_layout_file(notes_root: &Path) -> std::io::Result<HashMap<String, NotePosition>> {
    let path = notes_root.join("layout.json");
    reject_symlink(&path, "Workspace metadata cannot be a symlink")?;
    let raw = fs::read_to_string(path);
    let data = match raw {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| HashMap::new()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(err) => return Err(err),
    };
    Ok(data)
}

fn ensure_workspace_metadata(notes_root: &Path, notes: &[NoteFile]) -> std::io::Result<()> {
    let manifest_path = notes_root.join("manifest.json");
    let layout_path = notes_root.join("layout.json");
    reject_symlink(&manifest_path, "Workspace metadata cannot be a symlink")?;
    reject_symlink(&layout_path, "Workspace metadata cannot be a symlink")?;

    if !manifest_path.exists() {
        let paths = notes
            .iter()
            .map(|note| note.path.clone())
            .collect::<Vec<_>>();
        write_manifest_file(notes_root, &paths)?;
    }

    if !layout_path.exists() {
        write_layout_file(notes_root, &HashMap::new())?;
    }

    Ok(())
}

fn write_layout_file(
    notes_root: &Path,
    positions: &HashMap<String, NotePosition>,
) -> std::io::Result<()> {
    fs::create_dir_all(notes_root)?;
    let raw = format!(
        "{}\n",
        serde_json::to_string_pretty(positions).map_err(std::io::Error::other)?
    );
    write_if_changed(&notes_root.join("layout.json"), &raw)
}

fn write_if_changed(path: &Path, raw: &str) -> std::io::Result<()> {
    reject_symlink(path, "Workspace file cannot be a symlink")?;
    match fs::read_to_string(path) {
        Ok(existing) if existing == raw => Ok(()),
        Ok(_) => fs::write(path, raw),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => fs::write(path, raw),
        Err(err) => Err(err),
    }
}

fn atomic_write_file(
    path: &Path,
    raw: &[u8],
    expected_existing: Option<&[u8]>,
    max_existing_bytes: u64,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing parent folder"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid sidecar filename"))?;

    let mut temporary = None;
    for attempt in 0..1000u32 {
        let candidate = parent.join(format!(
            ".{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            now_ms()
                .saturating_mul(1000)
                .saturating_add(u64::from(attempt))
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let (temporary_path, mut temporary_file) = temporary.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Could not create a unique temporary sidecar file",
        )
    })?;

    let result = (|| {
        temporary_file.write_all(raw)?;
        temporary_file.sync_all()?;
        drop(temporary_file);

        reject_symlink(path, "Workspace file cannot be a symlink")?;
        let current = read_bounded_file(path, max_existing_bytes, "Sidecar")?;
        match (current, expected_existing) {
            (Some(current), Some(expected)) if current == expected => {}
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) | (Some(_), Some(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Sidecar changed while it was being saved",
                ));
            }
        }

        fs::rename(&temporary_path, path)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();

    if result.is_err() {
        fs::remove_file(&temporary_path).ok();
    }
    result
}

fn reject_symlink(path: &Path, message: &str) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, message))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn temp_notes_dir(name: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        let dir = env::temp_dir().join(format!("apex-notes-{}-{}", name, suffix));
        fs::create_dir_all(&dir).expect("create temp notes dir");
        dir
    }

    #[test]
    fn write_note_rejects_non_markdown_paths() {
        let notes = temp_notes_dir("non-md");
        let result = write_note_blocking(
            notes.to_string_lossy().into_owned(),
            "layout.json".to_string(),
            "{}".to_string(),
        );

        fs::remove_dir_all(notes).ok();
        assert!(result.is_err());
    }

    #[test]
    fn write_note_rejects_parent_traversal() {
        let notes = temp_notes_dir("parent-traversal");
        let result = write_note_blocking(
            notes.to_string_lossy().into_owned(),
            "../outside.md".to_string(),
            "# Outside\n".to_string(),
        );

        fs::remove_dir_all(notes).ok();
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn create_note_rejects_symlink_path_components() {
        use std::os::unix::fs::symlink;

        let notes = temp_notes_dir("symlink-notes");
        let outside = temp_notes_dir("symlink-outside");
        let link = notes.join("linked");
        symlink(&outside, &link).expect("create symlink");

        let result = create_note_blocking(
            notes.to_string_lossy().into_owned(),
            "linked/escape.md".to_string(),
            "# Escape\n".to_string(),
        );

        assert!(result.is_err());
        assert!(!outside.join("escape.md").exists());
        fs::remove_dir_all(notes).ok();
        fs::remove_dir_all(outside).ok();
    }

    #[test]
    fn create_workspace_starts_without_an_apex_note() {
        let parent = temp_notes_dir("workspace-parent");

        let workspace = create_workspace_blocking(
            parent.to_string_lossy().into_owned(),
            "New Project".to_string(),
        )
        .expect("create workspace");

        assert!(workspace.notes.is_empty());
        assert!(Path::new(&workspace.notes_path)
            .join("manifest.json")
            .is_file());
        assert_eq!(
            fs::read_to_string(Path::new(&workspace.notes_path).join("manifest.json"))
                .expect("read manifest"),
            "[]\n"
        );
        assert!(!Path::new(&workspace.notes_path).join("apex.md").exists());
        assert_eq!(workspace.annotations, AnnotationDocument::default());
        assert!(workspace.annotations_error.is_none());
        assert!(!Path::new(&workspace.notes_path)
            .join("annotations.json")
            .exists());
        assert_eq!(workspace.dates, DateDocument::default());
        assert!(workspace.dates_error.is_none());
        assert!(!Path::new(&workspace.notes_path).join("dates.json").exists());

        fs::remove_dir_all(parent).ok();
    }

    fn sample_annotations() -> AnnotationDocument {
        AnnotationDocument {
            version: ANNOTATIONS_VERSION,
            items: vec![
                AnnotationItem::Line(AnnotationLine {
                    id: "line-1".into(),
                    x1: 1.0,
                    y1: 2.0,
                    x2: 3.0,
                    y2: 4.0,
                    name: Some("Connector".into()),
                }),
                AnnotationItem::Stroke(AnnotationStroke {
                    id: "stroke-1".into(),
                    points: vec![
                        AnnotationPoint { x: 0.0, y: 0.0 },
                        AnnotationPoint { x: 1.0, y: 1.0 },
                    ],
                }),
            ],
        }
    }

    fn sample_dates() -> DateDocument {
        DateDocument {
            version: DATES_VERSION,
            notes: BTreeMap::from([(
                "nested/example.md".into(),
                NoteDates {
                    created: DateStamp {
                        day: Some("2024-02-29".into()),
                        estimated: false,
                    },
                    lines: vec![DateLine {
                        anchor: "0123456789abcdef0123456789abcdef".into(),
                        day: Some("2026-09-09".into()),
                        estimated: true,
                    }],
                },
            )]),
        }
    }

    fn sample_date_line() -> DateLine {
        DateLine {
            anchor: "0123456789abcdef0123456789abcdef".into(),
            day: None,
            estimated: false,
        }
    }

    #[test]
    fn missing_dates_load_empty_without_creating_a_file() {
        let notes = temp_notes_dir("dates-missing");

        let result = read_dates_file(&notes).expect("load missing dates");

        assert_eq!(result, DateDocument::default());
        assert!(!notes.join("dates.json").exists());
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn dates_round_trip_in_compact_form_without_touching_markdown() {
        let notes = temp_notes_dir("dates-round-trip");
        let note_path = notes.join("example.md");
        fs::write(
            &note_path,
            "---\ntitle: \"Example\"\nparent: null\n---\nBody\n",
        )
        .expect("write note");
        let before = fs::metadata(&note_path)
            .expect("inspect note before")
            .modified()
            .expect("note modified time before");
        let dates = sample_dates();

        write_dates_blocking(notes.to_string_lossy().into_owned(), dates.clone())
            .expect("write dates");

        assert_eq!(read_dates_file(&notes).expect("read dates"), dates);
        let raw = fs::read(notes.join("dates.json")).expect("read sidecar");
        assert_eq!(raw, serde_json::to_vec(&dates).expect("serialize dates"));
        assert_eq!(
            fs::metadata(&note_path)
                .expect("inspect note after")
                .modified()
                .expect("note modified time after"),
            before
        );
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn note_files_and_statuses_expose_optional_created_ms() {
        let notes = temp_notes_dir("created-ms");
        let path = notes.join("example.md");
        fs::write(&path, "# Example\n").expect("write note");
        let metadata = fs::metadata(&path).expect("inspect note");
        let expected = file_created_ms(&metadata);

        let note = read_note_file("example.md".into(), &path, &metadata).expect("read note");
        let statuses = list_note_files_blocking(notes.to_string_lossy().into_owned())
            .expect("list note files");

        assert_eq!(note.created_ms, expected);
        assert_eq!(statuses[0].created_ms, expected);
        let note_json = serde_json::to_value(note).expect("serialize note");
        let status_json = serde_json::to_value(&statuses[0]).expect("serialize status");
        if let Some(created_ms) = expected {
            assert_eq!(note_json["createdMs"], created_ms);
            assert_eq!(status_json["createdMs"], created_ms);
        } else {
            assert!(note_json.get("createdMs").is_none());
            assert!(status_json.get("createdMs").is_none());
        }
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn date_validation_accepts_real_leap_days_and_rejects_invalid_input() {
        validate_dates(&sample_dates()).expect("accept leap day");

        for day in [
            "2023-02-29",
            "1900-02-29",
            "0000-01-01",
            "2024-13-01",
            "2024-04-31",
            "2024-01-00",
            "2024-1-01",
            "2024-01-1",
            "2024-01-01T00:00:00Z",
        ] {
            assert!(
                validate_day(Some(day)).is_err(),
                "accepted invalid day {day}"
            );
        }
        validate_day(Some("2000-02-29")).expect("accept century leap day");

        let mut invalid_anchor = sample_dates();
        invalid_anchor
            .notes
            .get_mut("nested/example.md")
            .expect("sample note")
            .lines[0]
            .anchor = "0123456789ABCDEF0123456789ABCDEF".into();
        assert!(validate_dates(&invalid_anchor).is_err());
    }

    #[test]
    fn date_schema_rejects_unknown_fields() {
        let document = r#"{"version":1,"notes":{},"extra":true}"#;
        let note = r#"{"version":1,"notes":{"a.md":{"created":{"day":null,"estimated":false},"lines":[],"extra":true}}}"#;
        let stamp = r#"{"version":1,"notes":{"a.md":{"created":{"day":null,"estimated":false,"extra":true},"lines":[]}}}"#;
        let line = r#"{"version":1,"notes":{"a.md":{"created":{"day":null,"estimated":false},"lines":[{"anchor":"0123456789abcdef0123456789abcdef","day":null,"estimated":false,"extra":true}]}}}"#;
        let missing_stamp_day = r#"{"version":1,"notes":{"a.md":{"created":{"estimated":false},"lines":[]}}}"#;
        let missing_line_day = r#"{"version":1,"notes":{"a.md":{"created":{"day":null,"estimated":false},"lines":[{"anchor":"0123456789abcdef0123456789abcdef","estimated":false}]}}}"#;

        for raw in [
            document,
            note,
            stamp,
            line,
            missing_stamp_day,
            missing_line_day,
        ] {
            assert!(serde_json::from_str::<DateDocument>(raw).is_err());
        }
    }

    #[test]
    fn malformed_and_newer_dates_are_reported_and_never_overwritten() {
        let notes = temp_notes_dir("dates-corrupt");
        let path = notes.join("dates.json");
        for original in [
            b"{ definitely not json }".as_slice(),
            br#"{"version":2,"notes":{}}"#.as_slice(),
        ] {
            fs::write(&path, original).expect("write invalid sidecar");
            assert!(read_dates_file(&notes).is_err());
            assert!(
                write_dates_blocking(notes.to_string_lossy().into_owned(), sample_dates()).is_err()
            );
            assert_eq!(fs::read(&path).expect("reread invalid sidecar"), original);
        }
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn validated_date_snapshot_detects_replacement_before_atomic_write() {
        let notes = temp_notes_dir("dates-snapshot-race");
        let path = notes.join("dates.json");
        let original = serde_json::to_vec(&sample_dates()).expect("serialize valid dates");
        fs::write(&path, &original).expect("write valid dates");

        let expected = read_dates_snapshot(&notes)
            .expect("read bounded date snapshot")
            .expect("existing dates snapshot");
        parse_dates_snapshot(&expected).expect("validate exact snapshot");

        let replacement = br#"{"version":2,"notes":{}}"#;
        fs::write(&path, replacement).expect("replace dates after validation");
        let next = serde_json::to_vec(&DateDocument::default()).expect("serialize next dates");

        let error = atomic_write_file(&path, &next, Some(&expected), MAX_DATE_DOCUMENT_BYTES)
            .expect_err("reject replacement after validation");
        assert!(error
            .to_string()
            .contains("changed while it was being saved"));
        assert_eq!(fs::read(&path).expect("reread replaced dates"), replacement);
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn invalid_dates_are_never_persisted_over_valid_dates() {
        let notes = temp_notes_dir("dates-invalid-write");
        let path = notes.join("dates.json");
        write_dates_blocking(notes.to_string_lossy().into_owned(), sample_dates())
            .expect("write initial dates");
        let original = fs::read(&path).expect("read initial dates");
        let mut invalid = sample_dates();
        invalid
            .notes
            .get_mut("nested/example.md")
            .expect("sample note")
            .created
            .day = Some("2023-02-29".into());

        assert!(write_dates_blocking(notes.to_string_lossy().into_owned(), invalid).is_err());
        assert_eq!(fs::read(path).expect("reread dates"), original);
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn invalid_dates_do_not_prevent_the_workspace_from_opening() {
        let root = temp_notes_dir("dates-workspace-error");
        let notes = root.join("notes");
        fs::create_dir(&notes).expect("create notes folder");
        let invalid = br#"{"version":1,"notes":{"a.md":{"created":{"day":"2023-02-29","estimated":false},"lines":[]}}}"#;
        fs::write(notes.join("dates.json"), invalid).expect("write invalid dates");

        let workspace = workspace_from_paths(root.clone(), notes).expect("open workspace");

        assert_eq!(workspace.dates, DateDocument::default());
        assert!(workspace
            .dates_error
            .as_deref()
            .is_some_and(|error| error.contains("invalid calendar day")));
        assert_eq!(
            fs::read(root.join("notes/dates.json")).expect("reread invalid dates"),
            invalid
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn date_note_paths_must_be_canonical_relative_markdown_paths() {
        for path in [
            "../outside.md",
            "/absolute.md",
            "nested/../../outside.md",
            "nested\\outside.md",
            "nested/\0outside.md",
            "nested//outside.md",
            "./outside.md",
            "outside.txt",
        ] {
            let dates = DateDocument {
                version: DATES_VERSION,
                notes: BTreeMap::from([(
                    path.into(),
                    NoteDates {
                        created: DateStamp {
                            day: None,
                            estimated: false,
                        },
                        lines: vec![],
                    },
                )]),
            };
            assert!(
                validate_dates(&dates).is_err(),
                "accepted invalid path {path}"
            );
        }
    }

    #[test]
    fn date_validation_enforces_note_and_line_caps() {
        let too_many_notes = DateDocument {
            version: DATES_VERSION,
            notes: (0..=MAX_DATE_NOTES)
                .map(|index| {
                    (
                        format!("{}.md", index),
                        NoteDates {
                            created: DateStamp {
                                day: None,
                                estimated: false,
                            },
                            lines: vec![],
                        },
                    )
                })
                .collect(),
        };
        assert!(validate_dates(&too_many_notes).is_err());

        let too_many_for_one_note = DateDocument {
            version: DATES_VERSION,
            notes: BTreeMap::from([(
                "one.md".into(),
                NoteDates {
                    created: DateStamp {
                        day: None,
                        estimated: false,
                    },
                    lines: vec![sample_date_line(); MAX_DATE_LINES_PER_NOTE + 1],
                },
            )]),
        };
        assert!(validate_dates(&too_many_for_one_note).is_err());

        let too_many_total = DateDocument {
            version: DATES_VERSION,
            notes: BTreeMap::from([
                (
                    "one.md".into(),
                    NoteDates {
                        created: DateStamp {
                            day: None,
                            estimated: false,
                        },
                        lines: vec![sample_date_line(); MAX_DATE_LINES_PER_NOTE],
                    },
                ),
                (
                    "two.md".into(),
                    NoteDates {
                        created: DateStamp {
                            day: None,
                            estimated: false,
                        },
                        lines: vec![sample_date_line(); MAX_DATE_LINES_PER_NOTE],
                    },
                ),
                (
                    "three.md".into(),
                    NoteDates {
                        created: DateStamp {
                            day: None,
                            estimated: false,
                        },
                        lines: vec![sample_date_line()],
                    },
                ),
            ]),
        };
        assert!(validate_dates(&too_many_total).is_err());
    }

    #[test]
    fn oversized_date_files_are_rejected_before_reading() {
        let notes = temp_notes_dir("dates-oversized");
        let path = notes.join("dates.json");
        fs::write(&path, vec![b' '; MAX_DATE_DOCUMENT_BYTES as usize + 1])
            .expect("write oversized sidecar");

        let error = read_dates_file(&notes).expect_err("reject oversized sidecar");
        assert!(error.contains("byte limit"));
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn oversized_date_documents_are_rejected_before_writing() {
        let notes = temp_notes_dir("dates-write-oversized");
        let oversized_path = format!("{}.md", "a".repeat(MAX_DATE_DOCUMENT_BYTES as usize));
        let dates = DateDocument {
            version: DATES_VERSION,
            notes: BTreeMap::from([(
                oversized_path,
                NoteDates {
                    created: DateStamp {
                        day: None,
                        estimated: false,
                    },
                    lines: vec![],
                },
            )]),
        };

        let error = write_dates_blocking(notes.to_string_lossy().into_owned(), dates)
            .expect_err("reject oversized document");
        assert!(error.contains("byte limit"));
        assert!(!notes.join("dates.json").exists());
        fs::remove_dir_all(notes).ok();
    }

    #[cfg(unix)]
    #[test]
    fn date_sidecar_symlinks_are_never_read_or_written() {
        use std::os::unix::fs::symlink;

        let notes = temp_notes_dir("dates-symlink");
        let outside = temp_notes_dir("dates-symlink-outside");
        let target = outside.join("dates.json");
        let original = b"outside file";
        fs::write(&target, original).expect("write outside file");
        symlink(&target, notes.join("dates.json")).expect("create sidecar symlink");

        assert!(read_dates_file(&notes).is_err());
        assert!(
            write_dates_blocking(notes.to_string_lossy().into_owned(), sample_dates()).is_err()
        );
        assert_eq!(fs::read(target).expect("read outside file"), original);
        fs::remove_dir_all(notes).ok();
        fs::remove_dir_all(outside).ok();
    }

    #[test]
    fn missing_annotations_load_empty_without_creating_a_file() {
        let notes = temp_notes_dir("annotations-missing");

        let result = read_annotations_file(&notes).expect("load missing annotations");

        assert_eq!(result, AnnotationDocument::default());
        assert!(!notes.join("annotations.json").exists());
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn annotations_round_trip_through_the_native_writer() {
        let notes = temp_notes_dir("annotations-round-trip");
        let mut annotations = sample_annotations();
        annotations.items.push(AnnotationItem::Rectangle(AnnotationRectangle {
            id: "wide-rectangle".into(),
            x: -20.0,
            y: 30.0,
            width: 90.0,
            height: 25.0,
            name: Some("Wide area".into()),
        }));
        annotations.items.push(AnnotationItem::Square(AnnotationSquare {
            id: "legacy-square".into(),
            x: 4.0,
            y: 8.0,
            size: 12.0,
            name: None,
        }));

        write_annotations_blocking(notes.to_string_lossy().into_owned(), annotations.clone())
            .expect("write annotations");

        assert_eq!(
            read_annotations_file(&notes).expect("read annotations"),
            annotations
        );
        let raw = fs::read_to_string(notes.join("annotations.json")).expect("read sidecar");
        assert!(raw.contains("\"type\":\"line\""));
        assert!(!raw.ends_with('\n'));
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn near_limit_annotations_round_trip_in_the_exact_persisted_form() {
        let notes = temp_notes_dir("annotations-near-limit");
        let mut annotations = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Text(AnnotationText {
                id: "x".into(),
                x: 0.0,
                y: 0.0,
                text: String::new(),
            })],
        };
        let base_len = serde_json::to_string(&annotations)
            .expect("serialize base annotations")
            .len();
        let id_len = 1 + MAX_ANNOTATION_DOCUMENT_BYTES as usize - base_len;
        if let AnnotationItem::Text(text) = &mut annotations.items[0] {
            text.id = "x".repeat(id_len);
        }
        let expected = serde_json::to_string(&annotations).expect("serialize near-limit annotations");
        assert_eq!(expected.len(), MAX_ANNOTATION_DOCUMENT_BYTES as usize);

        write_annotations_blocking(notes.to_string_lossy().into_owned(), annotations.clone())
            .expect("write near-limit annotations");
        assert_eq!(
            fs::metadata(notes.join("annotations.json"))
                .expect("inspect sidecar")
                .len(),
            MAX_ANNOTATION_DOCUMENT_BYTES
        );
        assert_eq!(
            read_annotations_file(&notes).expect("read near-limit annotations"),
            annotations
        );
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn malformed_annotations_are_reported_and_never_overwritten() {
        let notes = temp_notes_dir("annotations-malformed");
        let path = notes.join("annotations.json");
        let malformed = b"{ definitely not json }";
        fs::write(&path, malformed).expect("write malformed sidecar");

        assert!(read_annotations_file(&notes).is_err());
        assert!(write_annotations_blocking(
            notes.to_string_lossy().into_owned(),
            sample_annotations()
        )
        .is_err());
        assert_eq!(fs::read(&path).expect("reread sidecar"), malformed);
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn newer_annotations_are_reported_and_never_overwritten() {
        let notes = temp_notes_dir("annotations-newer");
        let path = notes.join("annotations.json");
        let newer = br#"{"version":2,"items":[]}"#;
        fs::write(&path, newer).expect("write newer sidecar");

        let error = read_annotations_file(&notes).expect_err("reject newer version");
        assert!(error.contains("not supported"));
        assert!(write_annotations_blocking(
            notes.to_string_lossy().into_owned(),
            sample_annotations()
        )
        .is_err());
        assert_eq!(fs::read(&path).expect("reread sidecar"), newer);
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn invalid_annotations_do_not_prevent_the_workspace_from_opening() {
        let root = temp_notes_dir("annotations-workspace-error");
        let notes = root.join("notes");
        fs::create_dir(&notes).expect("create notes folder");
        fs::write(notes.join("annotations.json"), "not json").expect("write invalid sidecar");

        let workspace = workspace_from_paths(root.clone(), notes).expect("open workspace");

        assert_eq!(workspace.annotations, AnnotationDocument::default());
        assert!(workspace
            .annotations_error
            .as_deref()
            .is_some_and(|error| error.contains("invalid")));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn annotation_validation_enforces_ids_geometry_and_limits() {
        let mut duplicate = sample_annotations();
        if let AnnotationItem::Stroke(stroke) = &mut duplicate.items[1] {
            stroke.id = "line-1".into();
        }
        assert!(validate_annotations(&duplicate).is_err());

        let invalid_geometry = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Circle(AnnotationCircle {
                id: "circle-1".into(),
                cx: 0.0,
                cy: 0.0,
                radius: 0.0,
                name: None,
            })],
        };
        assert!(validate_annotations(&invalid_geometry).is_err());

        let oversized_name = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Square(AnnotationSquare {
                id: "square-1".into(),
                x: 0.0,
                y: 0.0,
                size: 1.0,
                name: Some("n".repeat(MAX_ANNOTATION_NAME_CHARS + 1)),
            })],
        };
        assert!(validate_annotations(&oversized_name).is_err());

        let oversized_text = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Text(AnnotationText {
                id: "text-1".into(),
                x: 0.0,
                y: 0.0,
                text: "t".repeat(MAX_ANNOTATION_TEXT_CHARS + 1),
            })],
        };
        assert!(validate_annotations(&oversized_text).is_err());

        let too_many_points = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Stroke(AnnotationStroke {
                id: "stroke-1".into(),
                points: (0..=MAX_STROKE_POINTS)
                    .map(|index| AnnotationPoint {
                        x: index as f64,
                        y: 0.0,
                    })
                    .collect(),
            })],
        };
        assert!(validate_annotations(&too_many_points).is_err());

        let strokes = (0..25)
            .map(|stroke_index| {
                AnnotationItem::Stroke(AnnotationStroke {
                    id: format!("stroke-{}", stroke_index),
                    points: (0..MAX_STROKE_POINTS)
                        .map(|point_index| AnnotationPoint {
                            x: point_index as f64,
                            y: stroke_index as f64,
                        })
                        .collect(),
                })
            })
            .collect();
        let too_many_total_points = AnnotationDocument {
            version: 1,
            items: strokes,
        };
        assert!(validate_annotations(&too_many_total_points).is_err());

        let non_finite = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Text(AnnotationText {
                id: "text-infinite".into(),
                x: f64::INFINITY,
                y: 0.0,
                text: "invalid".into(),
            })],
        };
        assert!(validate_annotations(&non_finite).is_err());

        let item = AnnotationItem::Text(AnnotationText {
            id: "text".into(),
            x: 0.0,
            y: 0.0,
            text: String::new(),
        });
        let too_many_items = AnnotationDocument {
            version: 1,
            items: vec![item; MAX_ANNOTATION_ITEMS + 1],
        };
        assert!(validate_annotations(&too_many_items).is_err());

        let exact_unicode_name = "😀".repeat(MAX_ANNOTATION_NAME_CHARS);
        let unicode_name = AnnotationDocument {
            version: 1,
            items: vec![AnnotationItem::Circle(AnnotationCircle {
                id: "unicode".into(),
                cx: 0.0,
                cy: 0.0,
                radius: 1.0,
                name: Some(exact_unicode_name),
            })],
        };
        assert!(validate_annotations(&unicode_name).is_ok());

        let too_much_text = AnnotationDocument {
            version: 1,
            items: (0..11)
                .map(|index| {
                    AnnotationItem::Text(AnnotationText {
                        id: format!("text-{}", index),
                        x: index as f64,
                        y: 0.0,
                        text: "t".repeat(MAX_ANNOTATION_TEXT_CHARS),
                    })
                })
                .collect(),
        };
        assert!(validate_annotations(&too_much_text).is_err());
    }

    #[test]
    fn annotation_validation_matches_shared_frontend_fixtures() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/annotations-parity.json"))
                .expect("parse parity fixtures");
        let valid: AnnotationDocument =
            serde_json::from_value(fixtures["valid"].clone()).expect("parse valid fixture");
        validate_annotations(&valid).expect("validate shared valid fixture");
        assert_eq!(annotation_id(&valid.items[0]), "  line-😀  ");
        if let AnnotationItem::Line(line) = &valid.items[0] {
            assert_eq!(line.name.as_deref(), Some("  external 😀 name  "));
        } else {
            panic!("expected line fixture");
        }
        for invalid in fixtures["invalid"].as_array().expect("invalid fixtures") {
            match serde_json::from_value::<AnnotationDocument>(invalid.clone()) {
                Ok(document) => assert!(validate_annotations(&document).is_err()),
                Err(_) => {}
            }
        }
    }

    #[test]
    fn oversized_annotation_files_are_rejected_before_reading() {
        let notes = temp_notes_dir("annotations-oversized");
        let path = notes.join("annotations.json");
        fs::write(
            &path,
            vec![b' '; MAX_ANNOTATION_DOCUMENT_BYTES as usize + 1],
        )
        .expect("write oversized sidecar");

        let error = read_annotations_file(&notes).expect_err("reject oversized sidecar");
        assert!(error.contains("byte limit"));
        fs::remove_dir_all(notes).ok();
    }

    #[test]
    fn annotation_schema_rejects_unknown_fields() {
        let raw = r#"{"version":1,"items":[{"type":"text","id":"t","x":0,"y":0,"text":"ok","extra":true}]}"#;
        assert!(serde_json::from_str::<AnnotationDocument>(raw).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn annotation_sidecar_symlinks_are_never_read_or_written() {
        use std::os::unix::fs::symlink;

        let notes = temp_notes_dir("annotations-symlink");
        let outside = temp_notes_dir("annotations-symlink-outside");
        let target = outside.join("annotations.json");
        let original = b"outside file";
        fs::write(&target, original).expect("write outside file");
        symlink(&target, notes.join("annotations.json")).expect("create sidecar symlink");

        assert!(read_annotations_file(&notes).is_err());
        assert!(write_annotations_blocking(
            notes.to_string_lossy().into_owned(),
            sample_annotations()
        )
        .is_err());
        assert_eq!(fs::read(target).expect("read outside file"), original);
        fs::remove_dir_all(notes).ok();
        fs::remove_dir_all(outside).ok();
    }

    #[cfg(unix)]
    #[test]
    fn read_workspace_rejects_symlink_notes_folder() {
        use std::os::unix::fs::symlink;

        let root = temp_notes_dir("symlink-root");
        let outside = temp_notes_dir("symlink-root-outside");
        symlink(&outside, root.join("notes")).expect("create notes symlink");

        let result = read_workspace_blocking(root.to_string_lossy().into_owned());

        assert!(result.is_err());
        fs::remove_dir_all(root).ok();
        fs::remove_dir_all(outside).ok();
    }

    #[test]
    fn normalize_recent_projects_dedupes_and_limits() {
        let mut projects = Vec::new();
        for index in 0..10 {
            projects.push(RecentProject {
                root_path: format!("/tmp/project-{}", index),
                name: format!("Project {}", index),
                last_opened_at: index,
            });
        }
        projects.push(RecentProject {
            root_path: "/tmp/project-9".to_string(),
            name: "Duplicate".to_string(),
            last_opened_at: 99,
        });

        let normalized = normalize_recent_projects(projects);

        assert_eq!(normalized.len(), 8);
        assert_eq!(normalized[0].root_path, "/tmp/project-9");
        assert_eq!(normalized[0].name, "Duplicate");
    }

    #[test]
    fn builds_main_production_update_download_url_in_native_code() {
        assert_eq!(
            main_production_dmg_url(),
            "https://github.com/boriemannetje/apex-notes/releases/download/main-production/apex-notes-main-macos-arm64.dmg"
        );
    }

    #[test]
    fn validates_release_commit_shape() {
        assert!(validate_release_commit("0192607e6d6aad1d69296c8f5e78bd113c2355f5").is_ok());
        assert!(validate_release_commit("0192607").is_ok());
        assert!(validate_release_commit("not-a-sha").is_err());
        assert!(validate_release_commit("").is_err());
    }
}

fn path_to_frontend(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str().map(ToOwned::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn slugify(value: &str) -> Option<String> {
    let slug = value
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    if slug.is_empty() {
        None
    } else {
        Some(slug)
    }
}

fn to_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}
