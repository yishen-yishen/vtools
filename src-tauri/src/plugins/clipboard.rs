pub(crate) mod preview;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, EventTarget, Manager};
use tokio::sync::{mpsc, oneshot};

use super::require;
use crate::{
    core::on_main,
    core::{
        apps::now,
        window::{Launcher, View},
        AppError, AppResult,
    },
    platform,
    platform::clipboard::{self, Content},
};

const MAX_ROWS: u32 = 200;
const PAGE_SIZE: usize = 30;
const MAX_TOTAL: i64 = 40 * 1024 * 1024;
const RETENTION: i64 = 7 * 86_400_000;
type Work = Box<dyn FnOnce(&mut Option<Connection>) + Send>;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum List {
    #[default]
    History,
    Favorites,
}

impl List {
    pub(crate) fn view(self) -> View {
        match self {
            Self::History => View::Clipboard,
            Self::Favorites => View::ClipboardFavorites,
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::History => "clipboard_items",
            Self::Favorites => "clipboard_favorites",
        }
    }

    fn revision(self, status: CaptureStatus) -> u64 {
        match self {
            Self::History => status.revision,
            Self::Favorites => status.favorites_revision,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CaptureStatus {
    pub revision: u64,
    pub favorites_revision: u64,
    pub phase: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    id: String,
    kind: &'static str,
    preview: String,
    last_seen_at: i64,
    favorite: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    revision: u64,
    items: Vec<Item>,
    cursor: Option<String>,
    status: CaptureStatus,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PasteOutcome {
    Pasted,
    Copied,
    PermissionRequired,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub(crate) enum Detail {
    Text(String),
    Image(String),
    Files(Vec<preview::FilePreview>),
}

pub(crate) struct History {
    generation: AtomicU64,
    revision: AtomicU64,
    favorites_revision: AtomicU64,
    phase: Mutex<&'static str>,
    queue: OnceLock<mpsc::Sender<Work>>,
    actions: Mutex<(String, u64)>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(1),
            revision: AtomicU64::new(0),
            favorites_revision: AtomicU64::new(0),
            phase: Mutex::new("starting"),
            queue: OnceLock::new(),
            actions: Mutex::default(),
        }
    }
}

impl History {
    pub fn start(&self, app: &AppHandle) {
        let (send, mut receive) = mpsc::channel::<Work>(24);
        if self.queue.set(send).is_err() {
            return;
        }
        let app_handle = app.clone();
        std::thread::spawn(move || {
            let mut db = app_handle.path().app_data_dir().ok().and_then(init);
            while let Some(work) = receive.blocking_recv() {
                work(&mut db);
            }
        });
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<Self>();
            let mut last = None;
            let mut generation = 0;
            let listener = clipboard::Listener::start();
            loop {
                let current = state.generation.load(Ordering::Acquire);
                if generation != current {
                    last = None;
                    generation = current;
                }
                match clipboard::observe(app.clone(), last).await {
                    Ok(sample) => {
                        last = Some(sample.sequence);
                        state.set_phase(&app, "recording");
                        if let Some(content) = sample.content {
                            let app = app.clone();
                            let worker = app.clone();
                            let result = state
                                .run(move |db| {
                                    let state = worker.state::<Self>();
                                    if state.generation.load(Ordering::Acquire) != current {
                                        return Ok(false);
                                    }
                                    let inserted = capture(db, content, || {
                                        state.generation.load(Ordering::Acquire) == current
                                    })?;
                                    if inserted {
                                        state.increment(&worker);
                                    }
                                    Ok(inserted)
                                })
                                .await;
                            if result.is_err() {
                                state.set_phase(&app, "storageError");
                            }
                        }
                    }
                    Err(AppError::PermissionDenied) => {
                        last = None;
                        state.set_phase(&app, "permission");
                    }
                    Err(_) => state.set_phase(&app, "unavailable"),
                }
                listener.wait().await;
            }
        });
    }

    pub fn barrier(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn status(&self) -> CaptureStatus {
        CaptureStatus {
            revision: self.revision.load(Ordering::Acquire),
            favorites_revision: self.favorites_revision.load(Ordering::Acquire),
            phase: *self.phase.lock().unwrap(),
        }
    }

    fn set_phase(&self, app: &AppHandle, phase: &'static str) {
        let mut current = self.phase.lock().unwrap();
        if *current == phase {
            return;
        }
        *current = phase;
        drop(current);
        self.emit(app);
    }

    fn increment(&self, app: &AppHandle) -> u64 {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.emit(app);
        revision
    }

    fn emit(&self, app: &AppHandle) {
        for window in ["launcher", "settings"] {
            let _ = app.emit_to(
                EventTarget::webview_window(window),
                "clipboard://changed",
                self.status(),
            );
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
    ) -> AppResult<T> {
        let queue = self.queue.get().ok_or(AppError::Unavailable)?;
        let (send, receive) = oneshot::channel();
        queue
            .try_send(Box::new(move |db| {
                let _ = send.send(db.as_mut().ok_or(AppError::StorageError).and_then(work));
            }))
            .map_err(|_| AppError::Unavailable)?;
        receive.await.map_err(|_| AppError::Unavailable)?
    }

    pub async fn query(
        app: AppHandle,
        session: String,
        query: String,
        cursor: Option<String>,
        list: List,
    ) -> AppResult<Page> {
        require(&app, &session, list.view())?;
        if query.len() > 384 {
            return Err(AppError::InvalidInput);
        }
        let state = app.state::<Self>();
        let worker = app.clone();
        let result = state
            .run(move |db| {
                let state = worker.state::<Self>();
                if matches!(list, List::History) && prune(db)? {
                    state.increment(&worker);
                }
                let status = state.status();
                let revision = list.revision(status);
                let before = parse_cursor(cursor.as_deref(), revision)?;
                let mut items = read_page(db, list, &query, before)?;
                let cursor = (items.len() > PAGE_SIZE).then(|| {
                    items.truncate(PAGE_SIZE);
                    let last = &items[PAGE_SIZE - 1];
                    format!("{}:{}:{}", revision, last.last_seen_at, last.id)
                });
                Ok(Page {
                    revision,
                    items,
                    cursor,
                    status,
                })
            })
            .await?;
        require(&app, &session, list.view())?;
        Ok(result)
    }

    pub async fn detail(
        app: AppHandle,
        session: String,
        id: String,
        list: List,
    ) -> AppResult<Detail> {
        require(&app, &session, list.view())?;
        let value = app
            .state::<Self>()
            .run(move |db| get(db, list, parse_id(&id)?))
            .await?;
        require(&app, &session, list.view())?;
        match value {
            Content::Text(text) => Ok(Detail::Text(text)),
            Content::Files(files) => Ok(Detail::Files(files.into_iter().map(Into::into).collect())),
            Content::Image(bytes) => Ok(Detail::Image(STANDARD.encode(bytes))),
        }
    }

    fn action(&self, session: &str, request: u64) -> AppResult<()> {
        if request == 0 || request >= 1 << 53 {
            return Err(AppError::InvalidInput);
        }
        let mut gate = self.actions.lock().unwrap();
        if gate.0 == session && gate.1 >= request {
            return Err(AppError::StaleSession);
        }
        *gate = (session.to_owned(), request);
        Ok(())
    }

    pub async fn restore(
        app: AppHandle,
        session: String,
        request: u64,
        id: String,
        paste: bool,
        list: List,
    ) -> AppResult<PasteOutcome> {
        require(&app, &session, list.view())?;
        let state = app.state::<Self>();
        state.action(&session, request)?;
        let value = state.run(move |db| get(db, list, parse_id(&id)?)).await?;
        require(&app, &session, list.view())?;
        let sequence = clipboard::write(app.clone(), value).await?;
        let pending = on_main(app.clone(), move |app| {
            let launcher = app.state::<Launcher>();
            launcher.require_view(&session, list.view())?;
            if !paste {
                launcher.hide(app, Some(&session), true)?;
                return Ok(Ok(None));
            }
            #[cfg(target_os = "macos")]
            if launcher.from_settings(&session) {
                let settings = app
                    .get_webview_window("settings")
                    .ok_or(AppError::Unavailable)?;
                let window = app
                    .get_webview_window("launcher")
                    .ok_or(AppError::Unavailable)?;
                if !platform::still_owns_focus(&window) {
                    return Ok(Err(PasteOutcome::Copied));
                }
                launcher.hide(app, Some(&session), false)?;
                platform::focus(&settings)?;
                return Ok(Err(if platform::paste_in_settings(&settings, sequence) {
                    PasteOutcome::Pasted
                } else {
                    PasteOutcome::Copied
                }));
            }
            if !platform::request_paste_access() {
                return Ok(Err(PasteOutcome::PermissionRequired));
            }
            Ok(Ok(launcher.close_for_paste(app, &session, list.view())?))
        })
        .await?;
        let (target, version) = match pending {
            Ok(Some(pending)) => pending,
            Ok(None) => return Ok(PasteOutcome::Copied),
            Err(outcome) => return Ok(outcome),
        };
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let target = target.clone();
            let outcome = on_main(app.clone(), move |app| {
                if app.state::<Launcher>().version() != version || clipboard::sequence() != sequence
                {
                    return Ok(Some(PasteOutcome::Copied));
                }
                match platform::paste_if_focused(&target, sequence) {
                    Ok(true) => Ok(Some(PasteOutcome::Pasted)),
                    Ok(false) => Ok(None),
                    Err(code) => {
                        tracing::debug!(?code, "automatic paste fell back to clipboard");
                        Ok(Some(PasteOutcome::Copied))
                    }
                }
            })
            .await?;
            if let Some(outcome) = outcome {
                return Ok(outcome);
            }
        }
        Ok(PasteOutcome::Copied)
    }

    pub async fn delete(
        app: AppHandle,
        session: String,
        request: u64,
        id: String,
        list: List,
    ) -> AppResult<()> {
        require(&app, &session, list.view())?;
        let state = app.state::<Self>();
        state.action(&session, request)?;
        let worker = app.clone();
        state
            .run(move |db| {
                require(&worker, &session, list.view())?;
                delete_item(db, list, parse_id(&id)?)?;
                let state = worker.state::<Self>();
                if matches!(list, List::Favorites) {
                    state.favorites_revision.fetch_add(1, Ordering::AcqRel);
                }
                state.increment(&worker);
                Ok(())
            })
            .await
    }

    pub async fn add_favorite(
        app: AppHandle,
        session: String,
        request: u64,
        id: String,
    ) -> AppResult<()> {
        require(&app, &session, View::Clipboard)?;
        let state = app.state::<Self>();
        state.action(&session, request)?;
        let worker = app.clone();
        state
            .run(move |db| {
                require(&worker, &session, View::Clipboard)?;
                if add_favorite(db, parse_id(&id)?)? {
                    let state = worker.state::<Self>();
                    state.favorites_revision.fetch_add(1, Ordering::AcqRel);
                    state.increment(&worker);
                }
                Ok(())
            })
            .await
    }

    pub async fn clear(app: AppHandle) -> AppResult<u64> {
        let state = app.state::<Self>();
        state.barrier();
        let worker = app.clone();
        state
            .run(move |db| {
                db.execute("DELETE FROM clipboard_items", [])
                    .map_err(storage)?;
                db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                    .map_err(storage)?;
                Ok(worker.state::<Self>().increment(&worker))
            })
            .await
    }
}

fn init(directory: PathBuf) -> Option<Connection> {
    std::fs::create_dir_all(&directory).ok()?;
    let db = Connection::open(directory.join("clipboard.db")).ok()?;
    db.busy_timeout(Duration::from_millis(500)).ok()?;
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .ok()?;
    if version > 2 {
        return None;
    }
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA secure_delete=ON;
        BEGIN;
        CREATE TABLE IF NOT EXISTS clipboard_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT, digest BLOB UNIQUE NOT NULL,
            kind TEXT NOT NULL, payload BLOB NOT NULL, preview TEXT NOT NULL, searchable TEXT NOT NULL,
            last_seen_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS clipboard_recency ON clipboard_items(last_seen_at DESC, id DESC);
        CREATE TABLE IF NOT EXISTS clipboard_favorites (
            id INTEGER PRIMARY KEY AUTOINCREMENT, digest BLOB UNIQUE NOT NULL,
            kind TEXT NOT NULL, payload BLOB NOT NULL, preview TEXT NOT NULL, searchable TEXT NOT NULL,
            last_seen_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS clipboard_favorites_recency ON clipboard_favorites(last_seen_at DESC, id DESC);
        PRAGMA user_version=2; COMMIT;").ok()?;
    prune(&db).ok()?;
    Some(db)
}

fn capture(
    db: &mut Connection,
    content: Content,
    current: impl FnOnce() -> bool,
) -> AppResult<bool> {
    let (kind, bytes, preview, search) = match content {
        Content::Text(text) if !text.trim().is_empty() => (
            "text",
            text.as_bytes().to_vec(),
            text.chars().take(160).collect(),
            text.to_lowercase(),
        ),
        Content::Image(bytes) if !bytes.is_empty() => {
            ("image", bytes, "图片".to_owned(), "图片 image".to_owned())
        }
        Content::Files(files) if !files.is_empty() => {
            let names = files
                .iter()
                .filter_map(|path| {
                    std::path::Path::new(path)
                        .file_name()
                        .map(|name| name.to_string_lossy())
                })
                .collect::<Vec<_>>()
                .join("、");
            (
                "files",
                serde_json::to_vec(&files).map_err(|_| AppError::InvalidInput)?,
                names.chars().take(160).collect(),
                names.to_lowercase(),
            )
        }
        _ => return Ok(false),
    };
    if bytes.len() > clipboard::MAX_IMAGE {
        return Ok(false);
    }
    let mut digest = Sha256::new();
    digest.update(kind.as_bytes());
    digest.update(&bytes);
    let digest: [u8; 32] = digest.finalize().into();
    let transaction = db.transaction().map_err(storage)?;
    transaction
        .execute(
            "INSERT INTO clipboard_items (digest,kind,payload,preview,searchable,last_seen_at)
        VALUES (?1,?2,?3,?4,?5,?6)
        ON CONFLICT(digest) DO UPDATE SET last_seen_at=excluded.last_seen_at",
            params![digest.as_slice(), kind, bytes, preview, search, now()],
        )
        .map_err(storage)?;
    prune(&transaction)?;
    if !current() {
        return Ok(false);
    }
    transaction.commit().map_err(storage)?;
    Ok(true)
}

fn prune(db: &Connection) -> AppResult<bool> {
    let removed = db
        .execute(
            "DELETE FROM clipboard_items WHERE last_seen_at < ?1 OR id IN
        (SELECT id FROM clipboard_items ORDER BY last_seen_at DESC, id DESC LIMIT -1 OFFSET ?2)",
            params![now().saturating_sub(RETENTION), MAX_ROWS],
        )
        .map_err(storage)?;
    let mut total: i64 = db
        .query_row(
            "SELECT COALESCE(SUM(length(payload)),0) FROM clipboard_items",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let mut changed = removed > 0;
    while total > MAX_TOTAL {
        let (id, len): (i64, i64) = db
            .query_row(
                "SELECT id,length(payload) FROM clipboard_items ORDER BY last_seen_at,id LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        db.execute("DELETE FROM clipboard_items WHERE id=?1", [id])
            .map_err(storage)?;
        total = total.saturating_sub(len);
        changed = true;
    }
    Ok(changed)
}

fn add_favorite(db: &Connection, id: i64) -> AppResult<bool> {
    let added_at = now();
    let cutoff = added_at.saturating_sub(RETENTION);
    let changed = db
        .execute(
            "INSERT INTO clipboard_favorites (digest,kind,payload,preview,searchable,last_seen_at)
        SELECT digest,kind,payload,preview,searchable,?2 FROM clipboard_items
        WHERE id=?1 AND last_seen_at>=?3
        ON CONFLICT(digest) DO NOTHING",
            params![id, added_at, cutoff],
        )
        .map_err(storage)?;
    if changed == 0
        && !db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM clipboard_items WHERE id=?1 AND last_seen_at>=?2)",
                params![id, cutoff],
                |row| row.get::<_, bool>(0),
            )
            .map_err(storage)?
    {
        return Err(AppError::NotFound);
    }
    Ok(changed > 0)
}

fn delete_item(db: &Connection, list: List, id: i64) -> AppResult<()> {
    let changed = db
        .execute(&format!("DELETE FROM {} WHERE id=?1", list.table()), [id])
        .map_err(storage)?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

fn read_page(db: &Connection, list: List, query: &str, before: (i64, i64)) -> AppResult<Vec<Item>> {
    let favorite = match list {
        List::History => "EXISTS(SELECT 1 FROM clipboard_favorites WHERE digest = item.digest)",
        List::Favorites => "1",
    };
    let mut query_rows = db
        .prepare(&format!(
            "SELECT id,kind,preview,last_seen_at,{favorite} FROM {} AS item
        WHERE instr(searchable, ?1) > 0 AND (last_seen_at < ?2 OR (last_seen_at = ?2 AND id < ?3))
        ORDER BY last_seen_at DESC, id DESC LIMIT ?4",
            list.table(),
        ))
        .map_err(storage)?;
    let rows = query_rows
        .query_map(
            params![
                query.trim().to_lowercase(),
                before.0,
                before.1,
                (PAGE_SIZE + 1) as i64
            ],
            |row| {
                let id: i64 = row.get(0)?;
                let kind: String = row.get(1)?;
                Ok(Item {
                    id: id.to_string(),
                    kind: kind_name(&kind),
                    preview: row.get(2)?,
                    last_seen_at: row.get(3)?,
                    favorite: row.get(4)?,
                })
            },
        )
        .map_err(storage)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)
}

fn get(db: &Connection, list: List, id: i64) -> AppResult<Content> {
    let value: Option<(String, Vec<u8>)> = db
        .query_row(
            &format!(
                "SELECT kind,payload FROM {} WHERE id=?1 AND last_seen_at>=?2",
                list.table()
            ),
            params![
                id,
                match list {
                    List::History => now().saturating_sub(RETENTION),
                    List::Favorites => 0,
                }
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let (kind, bytes) = value.ok_or(AppError::NotFound)?;
    match kind.as_str() {
        "text" => String::from_utf8(bytes)
            .map(Content::Text)
            .map_err(|_| AppError::StorageError),
        "image" => Ok(Content::Image(bytes)),
        "files" => serde_json::from_slice(&bytes)
            .map(Content::Files)
            .map_err(|_| AppError::StorageError),
        _ => Err(AppError::StorageError),
    }
}

fn parse_cursor(cursor: Option<&str>, revision: u64) -> AppResult<(i64, i64)> {
    let Some(value) = cursor else {
        return Ok(((1i64 << 53) - 1, i64::MAX));
    };
    let parts: Vec<_> = value.splitn(4, ':').collect();
    if parts.len() != 3 {
        return Err(AppError::InvalidInput);
    }
    if parts[0].parse::<u64>().ok() != Some(revision) {
        return Err(AppError::StaleRevision);
    }
    Ok((parse_id(parts[1])?, parse_id(parts[2])?))
}

fn parse_id(id: &str) -> AppResult<i64> {
    id.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or(AppError::InvalidInput)
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "image" => "image",
        "files" => "files",
        _ => "text",
    }
}

fn storage(_: rusqlite::Error) -> AppError {
    AppError::StorageError
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_survive_migration_restart_and_history_removal() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().to_owned();
        let mut db = init(directory.clone()).unwrap();
        db.execute_batch("DROP TABLE clipboard_favorites; PRAGMA user_version=1;")
            .unwrap();
        capture(&mut db, Content::Text("Keep this".into()), || true).unwrap();
        drop(db);

        let db = init(directory.clone()).unwrap();
        let before = parse_cursor(None, 0).unwrap();
        let history = read_page(&db, List::History, "keep", before).unwrap();
        let history_id = parse_id(&history[0].id).unwrap();
        assert!(!history[0].favorite);
        assert!(add_favorite(&db, history_id).unwrap());
        assert!(!add_favorite(&db, history_id).unwrap());
        assert!(read_page(&db, List::History, "keep", before).unwrap()[0].favorite);
        delete_item(&db, List::History, history_id).unwrap();
        db.execute("UPDATE clipboard_favorites SET last_seen_at=1", [])
            .unwrap();
        drop(db);

        let mut db = init(directory).unwrap();
        let favorites = read_page(&db, List::Favorites, "keep", before).unwrap();
        assert_eq!(favorites.len(), 1);
        let favorite_id = parse_id(&favorites[0].id).unwrap();
        assert!(
            matches!(get(&db, List::Favorites, favorite_id), Ok(Content::Text(text)) if text == "Keep this")
        );
        capture(&mut db, Content::Text("Keep this".into()), || true).unwrap();
        delete_item(&db, List::Favorites, favorite_id).unwrap();
        assert!(read_page(&db, List::Favorites, "", before)
            .unwrap()
            .is_empty());
        let history = read_page(&db, List::History, "keep", before).unwrap();
        assert_eq!(history.len(), 1);
        assert!(!history[0].favorite);
    }

    #[test]
    fn stale_capture_is_rolled_back() {
        let root = tempfile::tempdir().unwrap();
        let mut db = init(root.path().to_owned()).unwrap();
        assert!(!capture(&mut db, Content::Text("queued".into()), || false).unwrap());
        assert!(read_page(&db, List::History, "", (now() + 1, 100))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn search_matches_full_text_beyond_the_first_page_in_both_lists() {
        let root = tempfile::tempdir().unwrap();
        let mut db = init(root.path().to_owned()).unwrap();
        let before = parse_cursor(None, 0).unwrap();
        let text = format!("{} OlderMatch", "x".repeat(180));
        capture(&mut db, Content::Text(text), || true).unwrap();
        let id = parse_id(&read_page(&db, List::History, "", before).unwrap()[0].id).unwrap();
        add_favorite(&db, id).unwrap();

        for index in 0..=PAGE_SIZE {
            let text = format!("Recent entry {index}");
            capture(&mut db, Content::Text(text.clone()), || true).unwrap();
            let items = read_page(&db, List::History, &text, before).unwrap();
            add_favorite(&db, parse_id(&items[0].id).unwrap()).unwrap();
        }
        for list in [List::History, List::Favorites] {
            let recent = read_page(&db, list, "", before).unwrap();
            assert_eq!(recent.len(), PAGE_SIZE + 1);
            assert!(recent
                .iter()
                .all(|item| item.preview.starts_with("Recent entry")));
            let matches = read_page(&db, list, "oldermatch", before).unwrap();
            assert_eq!(matches.len(), 1);
            assert!(!matches[0].preview.contains("OlderMatch"));
        }
    }

    #[test]
    fn history_deduplicates_and_invalidates_stale_cursors() {
        let root = tempfile::tempdir().unwrap();
        let mut db = init(root.path().to_owned()).unwrap();
        capture(&mut db, Content::Text("Same".into()), || true).unwrap();
        capture(&mut db, Content::Text("Same".into()), || true).unwrap();
        let page = read_page(&db, List::History, "same", (now() + 1, 100)).unwrap();
        assert_eq!(page.len(), 1);
        assert!(matches!(
            get(&db, List::History, parse_id(&page[0].id).unwrap()).unwrap(),
            Content::Text(_)
        ));
        assert_eq!(
            parse_cursor(Some("2:100:1"), 3),
            Err(AppError::StaleRevision)
        );
    }
}
