//! Clip library: the Medal folder, the user's bookmarked folders, recent
//! projects and autosaved drafts. Shares Classic's data folder.
use serde::{Deserialize, Serialize};
use sl_envy_engine::{import, media, storage};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn read_json<T: for<'a> Deserialize<'a> + Default>(name: &str) -> T {
    std::fs::read(storage::data_dir().join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn write_json<T: Serialize>(name: &str, value: &T) -> Result<(), String> {
    let dir = storage::data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    storage::write_atomic(&dir.join(name), &serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?)
}

/// Where Medal keeps clips: the folder chosen in Classic, else the usual places.
pub fn medal_folder() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(bytes) = std::fs::read(storage::data_dir().join("medal-folder.json")) {
        if let Ok(p) = serde_json::from_slice::<PathBuf>(&bytes) { roots.push(p); }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        for f in ["Videos/Medal/Clips", "Videos/Medal", "Medal/Clips", "Medal", "Videos/Medal.tv", "Documents/Medal"] { roots.push(Path::new(&home).join(f)); }
    }
    for name in ["OneDrive", "OneDriveConsumer"] {
        if let Some(base) = std::env::var_os(name) { for d in ["Videos/Medal/Clips", "Videos/Medal"] { roots.push(Path::new(&base).join(d)); } }
    }
    for drive in ['C', 'D', 'E', 'F', 'G'] { for d in ["Medal/Clips", "Medal", "Videos/Medal"] { roots.push(format!("{drive}:/{d}").into()); } }
    roots.into_iter().find(|p| p.is_dir())
}

pub fn set_medal_folder(path: &Path) -> Result<(), String> { write_json("medal-folder.json", &path) }

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Bookmark { pub name: String, pub path: String }

#[derive(Serialize)]
pub struct Places { pub medal: Option<String>, pub bookmarks: Vec<Bookmark> }

pub fn places() -> Places {
    Places { medal: medal_folder().map(|p| p.display().to_string()), bookmarks: read_json("studio-bookmarks.json") }
}

pub fn add_bookmark(path: &Path) -> Result<Places, String> {
    let mut list: Vec<Bookmark> = read_json("studio-bookmarks.json");
    let text = path.display().to_string();
    if !list.iter().any(|b| b.path == text) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| text.clone());
        list.push(Bookmark { name, path: text });
        write_json("studio-bookmarks.json", &list)?;
    }
    Ok(places())
}

pub fn remove_bookmark(path: &str) -> Result<Places, String> {
    let mut list: Vec<Bookmark> = read_json("studio-bookmarks.json");
    list.retain(|b| b.path != path);
    write_json("studio-bookmarks.json", &list)?;
    Ok(places())
}

#[derive(Serialize)]
pub struct Clip { pub path: String, pub name: String, pub game: String, pub kind: &'static str, pub bytes: u64, pub modified: u64 }

fn kind_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if import::VIDEO.contains(&ext.as_str()) { Some("video") }
    else if import::AUDIO.contains(&ext.as_str()) { Some("audio") }
    else if import::IMAGE.contains(&ext.as_str()) { Some("image") }
    else { None }
}

/// Media in `folder` and its subfolders (three levels), newest first. The
/// game is the first subfolder under `folder`, as Medal sorts clips.
pub fn list(folder: &Path) -> Vec<Clip> {
    fn walk(root: &Path, dir: &Path, depth: u32, out: &mut Vec<Clip>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() { if depth < 3 { walk(root, &path, depth + 1, out); } continue; }
            let Some(kind) = kind_of(&path) else { continue };
            let meta = e.metadata().ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let game = rel.components().next().filter(|_| rel.components().count() > 1)
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .filter(|g| !["clips", "medal", "videos"].contains(&g.to_ascii_lowercase().as_str()))
                .unwrap_or_default();
            out.push(Clip { path: path.display().to_string(), name: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                game, kind, bytes: meta.map_or(0, |m| m.len()), modified });
        }
    }
    let mut out = Vec::new();
    walk(folder, folder, 0, &mut out);
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// A small JPEG poster for a video, cached in the data folder.
pub fn thumbnail(path: &Path) -> Result<Vec<u8>, String> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut h);
    let dir = storage::data_dir().join("Studio thumbnails");
    let cached = dir.join(format!("{:016x}.jpg", h.finish()));
    if let Ok(bytes) = std::fs::read(&cached) { return Ok(bytes); }
    if kind_of(path) == Some("image") { return std::fs::read(path).map_err(|e| e.to_string()); }
    let out = media::background_command(media::ffmpeg_path())
        .args(["-v", "error", "-ss", "1", "-i"]).arg(path)
        .args(["-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "5", "-f", "image2pipe", "-vcodec", "mjpeg", "-"])
        .output().map_err(|e| e.to_string())?;
    if out.stdout.is_empty() { return Err("No picture".into()); }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&cached, &out.stdout);
    Ok(out.stdout)
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Recent { pub name: String, pub path: String }

pub fn recent() -> Vec<Recent> {
    let list: Vec<Recent> = read_json("studio-recent.json");
    list.into_iter().filter(|r| Path::new(&r.path).is_file()).collect()
}

pub fn remember(path: &Path, name: &str) {
    let mut list: Vec<Recent> = read_json("studio-recent.json");
    let text = path.display().to_string();
    list.retain(|r| r.path != text);
    list.insert(0, Recent { name: name.into(), path: text });
    list.truncate(12);
    let _ = write_json("studio-recent.json", &list);
}

#[derive(Serialize)]
pub struct Draft { pub path: String, pub name: String, pub modified: u64 }

/// Autosaved drafts (Classic's and Studio's share the Recovery folder).
pub fn autosaves() -> Vec<Draft> {
    let mut out: Vec<Draft> = std::fs::read_dir(storage::data_dir().join("Recovery")).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| {
            let path = e.path();
            let modified = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let name = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .and_then(|v| v["name"].as_str().map(String::from)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Untitled edit".into());
            Draft { path: path.display().to_string(), name, modified }
        }).collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out.truncate(30);
    out
}

/// Reads the shared autosave interval from Preferences.
pub fn autosave_seconds() -> u64 {
    #[derive(Deserialize, Default)] #[serde(default)] struct P { autosave_seconds: u64 }
    let p: P = read_json("preferences.json");
    if p.autosave_seconds == 0 { 60 } else { p.autosave_seconds }
}
