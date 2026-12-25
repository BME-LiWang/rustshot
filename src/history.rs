use image::{imageops::FilterType, DynamicImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, OnceLock};

const MAX_HISTORY_ITEMS: usize = 40;
const HISTORY_QUEUE_CAPACITY: usize = 8;

static HISTORY_LOCK: Mutex<()> = Mutex::new(());
static HISTORY_SEQ: AtomicU64 = AtomicU64::new(1);

fn history_worker_tx() -> &'static SyncSender<(RgbaImage, String)> {
    static TX: OnceLock<SyncSender<(RgbaImage, String)>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(RgbaImage, String)>(HISTORY_QUEUE_CAPACITY);
        std::thread::Builder::new()
            .name("rustshot-history-worker".to_string())
            .spawn(move || {
                while let Ok((img, tag)) = rx.recv() {
                    let _ = record_history_sync(&img, &tag);
                }
            })
            .expect("spawn history worker");
        tx
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub timestamp: String,
    pub tag: String,
    pub width: u32,
    pub height: u32,
    pub image_file: String,
    pub thumb_file: String,
}

pub fn history_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let dir = if let Some(ref ed) = exe_dir {
        if ed.file_name().and_then(|n| n.to_str()) == Some("dist") {
            if let Some(parent_hist) = ed.parent().map(|p| p.join("history")) {
                if parent_hist.exists() {
                    let _ = std::fs::create_dir_all(&parent_hist);
                    return parent_hist;
                }
            }
        }
        ed.join("history")
    } else {
        PathBuf::from("history")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn index_path() -> PathBuf {
    history_dir().join("index.json")
}

/// Persist a screenshot into the rolling history archive via a bounded single-worker queue.
/// Non-blocking with backpressure: never spawns unbounded threads during rapid captures.
pub fn record_history(img: &RgbaImage, tag: &str) {
    let _ = history_worker_tx().try_send((img.clone(), tag.to_string()));
}

pub fn record_history_sync(img: &RgbaImage, tag: &str) -> Result<HistoryEntry, String> {
    let _g = HISTORY_LOCK.lock().unwrap();
    let dir = history_dir();
    let now = chrono::Local::now();
    let seq = HISTORY_SEQ.fetch_add(1, Ordering::Relaxed);
    let id = format!(
        "{}_{}_{}",
        now.format("%Y%m%d_%H%M%S"),
        now.timestamp_subsec_millis(),
        seq
    );
    let timestamp = now.format("%m-%d %H:%M:%S").to_string();
    let image_file = format!("{}.png", id);
    let thumb_file = format!("{}_thumb.png", id);

    img.save(dir.join(&image_file)).map_err(|e| e.to_string())?;

    // Save compact thumbnail (<= 260x160) for instant zero-lag Studio History grid rendering!
    let thumb = DynamicImage::ImageRgba8(img.clone())
        .thumbnail(260, 160)
        .to_rgba8();
    let _ = thumb.save(dir.join(&thumb_file));

    let entry = HistoryEntry {
        id,
        timestamp,
        tag: tag.to_string(),
        width: img.width(),
        height: img.height(),
        image_file,
        thumb_file,
    };

    let mut list = read_index_unlocked();
    list.insert(0, entry.clone());
    while list.len() > MAX_HISTORY_ITEMS {
        if let Some(old) = list.pop() {
            let _ = std::fs::remove_file(dir.join(&old.image_file));
            let _ = std::fs::remove_file(dir.join(&old.thumb_file));
        }
    }
    write_index_unlocked(&list)?;
    Ok(entry)
}

pub fn list_history() -> Vec<HistoryEntry> {
    let _g = HISTORY_LOCK.lock().unwrap();
    let dir = history_dir();
    read_index_unlocked()
        .into_iter()
        .filter(|e| dir.join(&e.image_file).exists())
        .collect()
}

pub fn load_history_image(entry: &HistoryEntry) -> Option<RgbaImage> {
    let path = history_dir().join(&entry.image_file);
    image::open(path).ok().map(|d| d.to_rgba8())
}

pub fn load_history_thumb(entry: &HistoryEntry) -> Option<RgbaImage> {
    let dir = history_dir();
    let tp = dir.join(&entry.thumb_file);
    if tp.exists() {
        if let Ok(d) = image::open(&tp) {
            return Some(d.to_rgba8());
        }
    }
    let full = image::open(dir.join(&entry.image_file)).ok()?;
    Some(full.resize(260, 160, FilterType::Triangle).to_rgba8())
}

pub fn latest_history_image() -> Option<RgbaImage> {
    let list = list_history();
    let first = list.first()?;
    load_history_image(first)
}

pub fn delete_history_entry(id: &str) {
    let _g = HISTORY_LOCK.lock().unwrap();
    let dir = history_dir();
    let mut list = read_index_unlocked();
    if let Some(pos) = list.iter().position(|e| e.id == id) {
        let removed = list.remove(pos);
        let _ = std::fs::remove_file(dir.join(&removed.image_file));
        let _ = std::fs::remove_file(dir.join(&removed.thumb_file));
        let _ = write_index_unlocked(&list);
    }
}

pub fn clear_history() {
    let _g = HISTORY_LOCK.lock().unwrap();
    let dir = history_dir();
    let list = read_index_unlocked();
    for e in list {
        let _ = std::fs::remove_file(dir.join(&e.image_file));
        let _ = std::fs::remove_file(dir.join(&e.thumb_file));
    }
    let _ = write_index_unlocked(&[]);
}

fn read_index_unlocked() -> Vec<HistoryEntry> {
    let p = index_path();
    if let Ok(s) = std::fs::read_to_string(p) {
        if let Ok(v) = serde_json::from_str::<Vec<HistoryEntry>>(&s) {
            return v;
        }
    }
    Vec::new()
}

fn write_index_unlocked(list: &[HistoryEntry]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(index_path(), json).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn test_history_record_load_and_delete() {
        let img = RgbaImage::from_pixel(64, 48, Rgba([30, 120, 220, 255]));
        let e1 = record_history_sync(&img, "测试1").unwrap();
        let e2 = record_history_sync(&img, "测试2").unwrap();
        assert_ne!(e1.id, e2.id, "Rapid consecutive captures must get distinct IDs");
        let loaded = load_history_image(&e1).unwrap();
        assert_eq!(loaded.dimensions(), (64, 48));
        delete_history_entry(&e1.id);
        delete_history_entry(&e2.id);
    }
}
