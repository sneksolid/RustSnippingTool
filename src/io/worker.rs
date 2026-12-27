//! Serialized background exports. Files are created exclusively to protect existing captures.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::editor::export::Snapshot;
use crate::error::{AppError, Result};
use crate::image::Bitmap;
use crate::platform::com::ComGuard;

use super::encode_png;

pub const WORK_READY: u32 = WM_APP + 42;

pub struct Session {
    pub original: Arc<Bitmap>,
    pub destination: PathBuf,
    stem: String,
    original_path: Mutex<Option<PathBuf>>,
}

impl Session {
    pub fn new(original: Arc<Bitmap>, destination: PathBuf) -> Self {
        Self {
            original,
            destination,
            stem: timestamp_stem(),
            original_path: Mutex::new(None),
        }
    }

    pub fn suggested_name(&self) -> String {
        format!("{}_edited.png", self.stem)
    }
}

pub enum Job {
    Original(Arc<Session>),
    Final(Arc<Session>, Snapshot),
    Save(Arc<Session>, Snapshot, Option<PathBuf>),
    Copy(Snapshot),
}

pub enum Outcome {
    Saved(String),
    Clipboard { bitmap: Arc<Bitmap>, png: Vec<u8> },
    Failed(String),
}

pub struct Worker {
    sender: Option<mpsc::Sender<Job>>,
    pub results: mpsc::Receiver<Outcome>,
    thread: Option<JoinHandle<()>>,
    pending: Arc<AtomicUsize>,
}

impl Worker {
    pub fn new(hwnd: HWND) -> Self {
        let (sender, jobs) = mpsc::channel();
        let (results_tx, results) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let thread_pending = Arc::clone(&pending);
        // HWND is an opaque value used only to post a wake-up message.
        let window = hwnd.0 as usize;
        let thread = thread::spawn(move || {
            let com = ComGuard::new_sta();
            for job in jobs {
                let outcome = match &com {
                    Ok(_) => execute(job).unwrap_or_else(|e| Outcome::Failed(e.to_string())),
                    Err(e) => Outcome::Failed(format!("COM initialization: {e}")),
                };
                if let Outcome::Failed(message) = &outcome {
                    crate::log_error!("background export failed: {message}");
                }
                let delivered = results_tx.send(outcome).is_ok();
                thread_pending.fetch_sub(1, Ordering::Release);
                if !delivered {
                    break;
                }
                // SAFETY: Posting a message does not access window-owned data. A destroyed
                // window can reject the message and the result remains in the channel.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(window as *mut _)),
                        WORK_READY,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
        Self {
            sender: Some(sender),
            results,
            thread: Some(thread),
            pending,
        }
    }

    pub fn submit(&self, job: Job) -> Result<()> {
        self.pending.fetch_add(1, Ordering::AcqRel);
        let result = match self.sender.as_ref() {
            Some(sender) => sender
                .send(job)
                .map_err(|_| AppError::message("export", "worker stopped")),
            None => Err(AppError::message("export", "worker stopped")),
        };
        if result.is_err() {
            self.pending.fetch_sub(1, Ordering::Release);
        }
        result
    }

    pub fn is_idle(&self) -> bool {
        self.pending.load(Ordering::Acquire) == 0
    }

    pub fn shutdown(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                crate::log_error!("export worker panicked");
            }
        }
    }
}

fn execute(job: Job) -> Result<Outcome> {
    match job {
        Job::Original(session) => {
            let path = ensure_original(&session)?;
            Ok(Outcome::Saved(format!(
                "Original saved: {}",
                path.display()
            )))
        }
        Job::Final(session, snapshot) => {
            let bitmap = snapshot.render_shared()?;
            let png = encode_png(&bitmap)?;
            let path = save_unique(
                &session.destination,
                &format!("{}_edited", session.stem),
                &png,
            )?;
            Ok(Outcome::Saved(format!(
                "Screenshot saved: {}",
                path.display()
            )))
        }
        Job::Save(session, snapshot, selected) => {
            let png = snapshot.encode_png()?;
            let path = if let Some(path) = selected {
                write_new(&path, &png)?;
                path
            } else {
                save_unique(
                    &session.destination,
                    &format!("{}_saved", session.stem),
                    &png,
                )?
            };
            Ok(Outcome::Saved(format!("Saved: {}", path.display())))
        }
        Job::Copy(snapshot) => {
            let bitmap = snapshot.render_shared()?;
            let png = encode_png(&bitmap)?;
            Ok(Outcome::Clipboard { bitmap, png })
        }
    }
}

fn ensure_original(session: &Session) -> Result<PathBuf> {
    let mut guard = session
        .original_path
        .lock()
        .map_err(|_| AppError::message("save", "session poisoned"))?;
    if let Some(path) = guard.as_ref() {
        return Ok(path.clone());
    }
    let png = encode_png(&session.original)?;
    let path = save_unique(
        &session.destination,
        &format!("{}_original", session.stem),
        &png,
    )?;
    *guard = Some(path.clone());
    Ok(path)
}

fn save_unique(dir: &Path, stem: &str, bytes: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .map_err(|e| AppError::message("create destination", format!("{}: {e}", dir.display())))?;
    for index in 0..10000 {
        let name = if index == 0 {
            format!("{stem}.png")
        } else {
            format!("{stem}_{index:03}.png")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(AppError::message(
                        "write PNG",
                        format!("{}: {e}", path.display()),
                    ));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(AppError::message(
                    "create PNG",
                    format!("{}: {e}", path.display()),
                ));
            }
        }
    }
    Err(AppError::message(
        "save",
        "filename collision limit reached",
    ))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| AppError::message("create PNG", format!("{}: {e}", path.display())))?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(AppError::message(
            "write PNG",
            format!("{}: {e}", path.display()),
        ));
    }
    Ok(())
}

fn timestamp_stem() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = elapsed.as_secs();
    // Gregorian civil date from days since the Unix epoch, in UTC.
    let z = (seconds / 86400) as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let time = seconds % 86400;
    format!(
        "Snip_{year:04}{month:02}{day:02}_{:02}{:02}{:02}_{:03}Z",
        time / 3600,
        time / 60 % 60,
        time % 60,
        elapsed.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::com::ComGuard;

    #[test]
    fn collisions_do_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("snipping-save-test-{}", timestamp_stem()));
        let first = save_unique(&dir, "capture", b"original").unwrap();
        let second = save_unique(&dir, "capture", b"edited").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"original");
        assert_eq!(fs::read(&second).unwrap(), b"edited");
        assert!(write_new(&first, b"overwrite").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn selected_destination_is_used_and_failure_never_falls_back() {
        let _com = ComGuard::new_sta().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "snipping-destination-{}-{}",
            std::process::id(),
            timestamp_stem()
        ));
        fs::create_dir_all(&dir).unwrap();
        let selected = dir.join("selected");
        let session = Arc::new(Session::new(
            Arc::new(Bitmap::new(2, 2).unwrap()),
            selected.clone(),
        ));
        let original = ensure_original(&session).unwrap();
        assert_eq!(original.parent(), Some(selected.as_path()));
        let bytes = fs::read(&original).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(ensure_original(&session).unwrap(), original);
        let unavailable = dir.join("not-a-directory");
        fs::write(&unavailable, b"occupied").unwrap();
        let failed = Session::new(Arc::clone(&session.original), unavailable);
        assert!(ensure_original(&failed).is_err());
        assert_eq!(fs::read(original).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn final_export_saves_an_edited_result_without_implicit_original() {
        let _com = ComGuard::new_sta().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "snipping-final-{}-{}",
            std::process::id(),
            timestamp_stem()
        ));
        fs::create_dir_all(&dir).unwrap();
        let bitmap = Arc::new(Bitmap::new(2, 2).unwrap());
        let session = Arc::new(Session::new(bitmap, dir.clone()));
        let document = crate::editor::Document::new(Bitmap::new(2, 2).unwrap());
        let outcome = execute(Job::Final(Arc::clone(&session), Snapshot::from(&document))).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)));
        let files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        assert_eq!(files.len(), 1);
        assert!(
            files[0]
                .file_name()
                .to_string_lossy()
                .ends_with("_edited.png")
        );
        assert!(session.original_path.lock().unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
