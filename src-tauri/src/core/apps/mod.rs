mod icons;
mod search;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex, OnceLock, RwLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use notify::{RecursiveMode, Watcher};
use nucleo_matcher::Matcher;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, EventTarget, Manager};
use tokio::sync::Semaphore;

use super::{AppError, AppResult};
use crate::platform::apps::{self, Candidate, Target};

pub(crate) use icons::{get as get_icon, serve};
pub(crate) enum Authorized {
    Application(Target),
    Settings,
    View(super::window::View),
}
const MAX_APPS: usize = 8_000;
const MAX_SAFE_NUMBER: u64 = (1 << 53) - 1;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultAction {
    id: &'static str,
    label: &'static str,
    primary: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResult {
    pub id: String,
    provider_id: &'static str,
    kind: &'static str,
    title: String,
    subtitle: Option<String>,
    pub icon_key: Option<String>,
    actions: [ResultAction; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResponse {
    session_id: String,
    request_id: u64,
    snapshot_revision: u64,
    pub results: Vec<SearchResult>,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    job_id: u64,
    revision: u64,
    phase: &'static str,
    count: usize,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Usage {
    count: u32,
    last: i64,
}

struct Entry {
    id: String,
    icon_key: String,
    app: Candidate,
    fields: search::Fields,
    subtitle: Option<String>,
    usage: Usage,
}

#[derive(Default)]
struct Snapshot {
    revision: u64,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct Requests {
    session: String,
    latest_query: u64,
    results: HashSet<String>,
    executed: u64,
}

pub(crate) struct Registry {
    snapshot: RwLock<Arc<Snapshot>>,
    status: Mutex<Status>,
    requests: Mutex<Requests>,
    searches: Semaphore,
    icon_pending: Semaphore,
    icon_jobs: Semaphore,
    icon_flight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    icon_failures: Mutex<HashSet<String>>,
    queue: OnceLock<SyncSender<()>>,
    refresh: AtomicBool,
    usage: Mutex<HashMap<String, Usage>>,
    cache_dir: OnceLock<PathBuf>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            snapshot: Default::default(),
            status: Mutex::new(Status {
                phase: "loading",
                ..Status::default()
            }),
            requests: Default::default(),
            searches: Semaphore::new(2),
            icon_pending: Semaphore::new(32),
            icon_jobs: Semaphore::new(4),
            icon_flight: Default::default(),
            icon_failures: Default::default(),
            queue: Default::default(),
            refresh: AtomicBool::new(false),
            usage: Default::default(),
            cache_dir: Default::default(),
        }
    }
}

impl Registry {
    pub fn start(&self, app: &AppHandle) {
        if let Ok(path) = app.path().app_cache_dir() {
            let _ = self.cache_dir.set(path.join("icons"));
        }
        let (send, receive) = mpsc::sync_channel(1);
        if self.queue.set(send).is_err() {
            return;
        }

        let app = app.clone();
        std::thread::spawn(move || {
            let state = app.state::<Registry>();
            let db = app
                .path()
                .app_data_dir()
                .ok()
                .and_then(|path| {
                    std::fs::create_dir_all(&path).ok()?;
                    Connection::open(path.join("launcher.db")).ok()
                })
                .filter(|db| configure(db).is_ok());
            let mut sources = BTreeMap::new();
            let mut usage = HashMap::new();
            if let Some(db) = &db {
                (sources, usage) = load(db).unwrap_or_default();
                let custom = app.state::<super::shortcut::Shortcuts>().app_dirs();
                sources.retain(|source, _| apps::keep_source(source, &custom));
                state.replace(&app, &sources, &usage, "loading");
            }
            let notify_app = app.clone();
            let mut watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    if event.is_ok_and(|event| {
                        event.kind.is_modify() || event.kind.is_create() || event.kind.is_remove()
                    }) {
                        notify_app.state::<Registry>().request_refresh();
                    }
                })
                .ok();
            let mut watched = HashSet::new();
            let period = Duration::from_secs(300);
            let mut next_scan = std::time::Instant::now();
            let mut incomplete = false;
            loop {
                let rescan = state.refresh.swap(false, Ordering::AcqRel)
                    || std::time::Instant::now() >= next_scan;
                if rescan {
                    {
                        let mut status = state.status.lock().unwrap();
                        status.phase = "scanning";
                        status.job_id += 1;
                    }
                    state.emit_status(&app);
                    let custom = app.state::<super::shortcut::Shortcuts>().app_dirs();
                    sources.retain(|source, _| apps::keep_source(source, &custom));
                    let roots: HashSet<_> = apps::watch_roots(&custom)
                        .into_iter()
                        .filter(|root| root.is_dir())
                        .collect();
                    if let Some(watcher) = &mut watcher {
                        for root in watched.difference(&roots) {
                            let _ = watcher.unwatch(root);
                        }
                        for root in roots.difference(&watched) {
                            let _ = watcher.watch(root, RecursiveMode::Recursive);
                        }
                    }
                    watched = roots;
                    let reports = apps::scan(&custom);
                    incomplete = reports.is_empty();
                    for report in reports {
                        incomplete |= !report.complete;
                        merge(&mut sources, report);
                    }
                    next_scan = std::time::Instant::now() + period;
                    state.icon_failures.lock().unwrap().clear();
                }
                let pending = std::mem::take(&mut *state.usage.lock().unwrap());
                let has_usage = !pending.is_empty();
                for (id, update) in pending {
                    let used = usage.entry(id).or_insert_with(Usage::default);
                    used.count = used.count.saturating_add(update.count);
                    used.last = used.last.max(update.last);
                }
                if rescan || has_usage {
                    let stored = db
                        .as_ref()
                        .is_some_and(|db| persist(db, &sources, &usage).is_ok());
                    let phase = if !stored {
                        "storageError"
                    } else if incomplete {
                        "partial"
                    } else {
                        "ready"
                    };
                    state.replace(&app, &sources, &usage, phase);
                    if rescan {
                        icons::prune(state.cache_dir.get());
                    }
                }
                match receive
                    .recv_timeout(next_scan.saturating_duration_since(std::time::Instant::now()))
                {
                    Ok(()) if state.refresh.load(Ordering::Acquire) => {
                        std::thread::sleep(Duration::from_millis(750));
                        while receive.try_recv().is_ok() {}
                    }
                    Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }

    pub fn request_refresh(&self) -> u64 {
        self.refresh.store(true, Ordering::Release);
        self.wake();
        let status = self.status();
        status.job_id + u64::from(status.phase != "scanning")
    }

    fn wake(&self) {
        if let Some(queue) = self.queue.get() {
            let _ = queue.try_send(());
        }
    }

    pub fn status(&self) -> Status {
        *self.status.lock().unwrap()
    }

    fn emit_status(&self, app: &AppHandle) {
        for window in ["launcher", "settings"] {
            let _ = app.emit_to(
                EventTarget::webview_window(window),
                "apps://status",
                self.status(),
            );
        }
    }

    fn replace(
        &self,
        app: &AppHandle,
        sources: &BTreeMap<String, Vec<Candidate>>,
        usage: &HashMap<String, Usage>,
        phase: &'static str,
    ) {
        let mut snapshot = Snapshot::default();
        let mut ids = HashSet::new();
        let shell_identities: HashSet<_> = sources
            .get("apps-folder")
            .into_iter()
            .flatten()
            .filter_map(|app| app.identity_hint.as_deref())
            .collect();
        for (source, candidate) in sources
            .iter()
            .flat_map(|(source, apps)| apps.iter().map(move |app| (source, app)))
            .take(MAX_APPS)
        {
            if source != "apps-folder"
                && candidate
                    .identity_hint
                    .as_deref()
                    .is_some_and(|identity| shell_identities.contains(identity))
            {
                continue;
            }
            let id = stable_id(&candidate.target);
            if ids.insert(id.clone()) {
                snapshot.entries.push(Entry {
                    icon_key: hash(format!("v2:128:{id}:{}", candidate.fingerprint).as_bytes()),
                    fields: search::Fields::new(
                        std::iter::once(&candidate.name).chain(&candidate.aliases),
                    ),
                    usage: usage.get(&id).copied().unwrap_or_default(),
                    app: candidate.clone(),
                    id,
                    subtitle: None,
                });
            }
        }
        let mut names = HashMap::new();
        for entry in &snapshot.entries {
            *names
                .entry(entry.fields.primary().to_owned())
                .or_insert(0u32) += 1;
        }
        for entry in &mut snapshot.entries {
            if names[entry.fields.primary()] > 1 {
                entry.subtitle = Some(entry.app.context.clone());
            }
        }
        let mut current = self.snapshot.write().unwrap();
        snapshot.revision = current.revision + 1;
        let mut status = self.status.lock().unwrap();
        status.revision = snapshot.revision;
        status.count = snapshot.entries.len();
        status.phase = phase;
        *current = Arc::new(snapshot);
        drop(status);
        drop(current);
        self.emit_status(app);
    }

    pub async fn query(
        app: AppHandle,
        session: String,
        request: u64,
        text: String,
        limit: Option<usize>,
    ) -> AppResult<SearchResponse> {
        if request == 0 || request > MAX_SAFE_NUMBER || text.chars().take(257).count() > 256 {
            return Err(AppError::InvalidInput);
        }
        let state = app.state::<Registry>();
        if app
            .state::<super::window::Launcher>()
            .require_view(&session, super::window::View::Search)
            .is_err()
        {
            return Err(AppError::StaleSession);
        }
        {
            let mut gate = state.requests.lock().unwrap();
            if gate.session != session {
                *gate = Requests {
                    session: session.clone(),
                    ..Requests::default()
                };
            }
            if request <= gate.latest_query {
                return Err(AppError::StaleSession);
            }
            gate.latest_query = request;
        }
        let _permit = state
            .searches
            .acquire()
            .await
            .map_err(|_| AppError::Unavailable)?;
        if !state.latest(&session, request) {
            return Err(AppError::StaleSession);
        }
        let snapshot = state.snapshot.read().unwrap().clone();
        let preferences = app.state::<super::shortcut::Shortcuts>().preferences();
        let (revision, results) = tauri::async_runtime::spawn_blocking(move || {
            (
                snapshot.revision,
                snapshot.search(&text, limit.unwrap_or(20).clamp(1, 50), &preferences),
            )
        })
        .await
        .map_err(|_| AppError::Internal)?;
        let mut gate = state.requests.lock().unwrap();
        if gate.session != session
            || gate.latest_query != request
            || app
                .state::<super::window::Launcher>()
                .require_view(&session, super::window::View::Search)
                .is_err()
        {
            return Err(AppError::StaleSession);
        }
        gate.results = results.iter().map(|item| item.id.clone()).collect();
        Ok(SearchResponse {
            session_id: session,
            request_id: request,
            snapshot_revision: revision,
            results,
        })
    }

    fn latest(&self, session: &str, request: u64) -> bool {
        let gate = self.requests.lock().unwrap();
        gate.session == session && gate.latest_query == request
    }

    pub fn authorize(
        &self,
        session: &str,
        request: u64,
        id: &str,
        action: &str,
    ) -> AppResult<Authorized> {
        if request == 0 || request > MAX_SAFE_NUMBER {
            return Err(AppError::InvalidInput);
        }
        let mut gate = self.requests.lock().unwrap();
        if gate.session != session || request <= gate.executed {
            return Err(AppError::StaleSession);
        }
        if !gate.results.contains(id) {
            return Err(AppError::NotFound);
        }
        let target =
            if let Some(command) = crate::plugins::COMMANDS.iter().find(|item| item.id == id) {
                if action != "open" {
                    return Err(AppError::Unauthorized);
                }
                command.view.map_or(Authorized::Settings, Authorized::View)
            } else if action == "launch" {
                let snap = self.snapshot.read().unwrap();
                Authorized::Application(
                    snap.entries
                        .iter()
                        .find(|entry| entry.id == id)
                        .ok_or(AppError::NotFound)?
                        .app
                        .target
                        .clone(),
                )
            } else {
                return Err(AppError::Unauthorized);
            };
        gate.executed = request;
        Ok(target)
    }

    pub fn authorize_icon(&self, session: &str, key: &str) -> AppResult<()> {
        let gate = self.requests.lock().unwrap();
        if gate.session != session {
            return Err(AppError::StaleSession);
        }
        let snapshot = self.snapshot.read().unwrap();
        if snapshot
            .entries
            .iter()
            .any(|entry| entry.icon_key == key && gate.results.contains(&entry.id))
        {
            Ok(())
        } else {
            Err(AppError::NotFound)
        }
    }

    pub fn record_launch(&self, id: String) {
        let mut usage = self.usage.lock().unwrap();
        let used = usage.entry(id).or_default();
        used.count = used.count.saturating_add(1);
        used.last = now();
        drop(usage);
        self.wake();
    }
}

fn merge(sources: &mut BTreeMap<String, Vec<Candidate>>, report: apps::SourceScan) {
    let old = sources.entry(report.source).or_default();
    if report.complete {
        *old = report.apps;
    } else {
        for app in report.apps {
            if let Some(entry) = old.iter_mut().find(|entry| entry.target == app.target) {
                *entry = app;
            } else {
                old.push(app);
            }
        }
    }
}

impl Snapshot {
    fn search(
        &self,
        text: &str,
        limit: usize,
        preferences: &crate::plugins::Preferences,
    ) -> Vec<SearchResult> {
        let query = search::normalize(text);
        if query.is_empty() {
            return Vec::new();
        }
        let atom = search::query_atom(&query);
        let mut matcher = Matcher::default();
        let mut buffer = Vec::new();
        let mut hits = self
            .entries
            .iter()
            .filter_map(|entry| {
                let (tier, score) = entry
                    .fields
                    .rank(&query, &mut matcher, &atom, &mut buffer)?;
                let recency = now().saturating_sub(entry.usage.last);
                let bonus = entry.usage.count.min(6)
                    + if entry.usage.last > 0 && recency < 7 * 86_400_000 {
                        4
                    } else {
                        0
                    };
                Some((entry, tier, score + bonus))
            })
            .collect::<Vec<_>>();
        hits.sort_unstable_by(|(left, lt, ls), (right, rt, rs)| {
            rt.cmp(lt)
                .then(rs.cmp(ls))
                .then(right.usage.last.cmp(&left.usage.last))
                .then(left.fields.primary().cmp(right.fields.primary()))
                .then(left.id.cmp(&right.id))
        });
        let commands = crate::plugins::COMMANDS
            .iter()
            .filter(|command| command.view.is_none_or(|view| preferences.allows(view)));
        let mut merged = hits
            .into_iter()
            .take(limit)
            .map(|(app, tier, score)| {
                (
                    (tier, score),
                    SearchResult {
                        id: app.id.clone(),
                        kind: "application",
                        provider_id: "apps",
                        title: app.app.name.clone(),
                        subtitle: app.subtitle.clone(),
                        icon_key: Some(app.icon_key.clone()),
                        actions: [ResultAction {
                            id: "launch",
                            label: "打开",
                            primary: true,
                        }],
                    },
                )
            })
            .collect::<Vec<_>>();
        for command in commands {
            let fields = search::Fields::new(
                std::iter::once(command.title).chain(command.aliases.iter().copied()),
            );
            if let Some(rank) = fields.rank(&query, &mut matcher, &atom, &mut buffer) {
                let index = merged.partition_point(|(current, _)| *current >= rank);
                merged.insert(index, (rank, command_result(command)));
            }
        }
        merged
            .into_iter()
            .take(limit)
            .map(|(_, result)| result)
            .collect()
    }
}

fn command_result(command: &crate::plugins::Command) -> SearchResult {
    SearchResult {
        id: command.id.to_owned(),
        kind: match command.view {
            None | Some(super::window::View::Shutdown | super::window::View::Sleep) => "command",
            Some(_) => "plugin",
        },
        provider_id: "commands",
        title: command.title.to_owned(),
        subtitle: None,
        icon_key: None,
        actions: [ResultAction {
            id: "open",
            label: "打开",
            primary: true,
        }],
    }
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut hex, "{byte:02x}").expect("writing hex to a String is infallible");
    }
    hex
}

fn stable_id(target: &Target) -> String {
    let encoded = serde_json::to_vec(target).expect("target contains only native identity bytes");
    hash(&encoded)
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(MAX_SAFE_NUMBER.into()) as i64
}

type Stored = (BTreeMap<String, Vec<Candidate>>, HashMap<String, Usage>);

fn configure(db: &Connection) -> rusqlite::Result<()> {
    db.busy_timeout(Duration::from_millis(500))?;
    let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    db.execute_batch("BEGIN;
        CREATE TABLE IF NOT EXISTS apps (id TEXT PRIMARY KEY, source TEXT NOT NULL, entry TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS app_usage (app_id TEXT PRIMARY KEY, launch_count INTEGER NOT NULL, last_launched_at INTEGER NOT NULL);
        PRAGMA user_version=1;
        COMMIT;")
}

fn load(db: &Connection) -> rusqlite::Result<Stored> {
    let mut sources = BTreeMap::<String, Vec<Candidate>>::new();
    let mut usage = HashMap::new();
    let mut entries = db.prepare("SELECT source, entry FROM apps ORDER BY id LIMIT 8000")?;
    let mut rows = entries.query([])?;
    while let Some(row) = rows.next()? {
        let row_entry = row.get::<_, String>(1)?;
        if let Ok(entry) = serde_json::from_str(&row_entry) {
            sources.entry(row.get(0)?).or_default().push(entry);
        }
    }
    let mut statement = db.prepare("SELECT app_id, launch_count, last_launched_at FROM app_usage ORDER BY last_launched_at DESC LIMIT 8000")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        usage.insert(
            row.get(0)?,
            Usage {
                count: row.get(1)?,
                last: row.get(2)?,
            },
        );
    }
    Ok((sources, usage))
}

fn persist(
    db: &Connection,
    sources: &BTreeMap<String, Vec<Candidate>>,
    usage: &HashMap<String, Usage>,
) -> rusqlite::Result<()> {
    let transaction = db.unchecked_transaction()?;
    transaction.execute("DELETE FROM apps", [])?;
    {
        let mut entry = transaction
            .prepare_cached("INSERT OR IGNORE INTO apps (id, source, entry) VALUES (?1, ?2, ?3)")?;
        for (source, app) in sources
            .iter()
            .flat_map(|(source, apps)| apps.iter().map(move |app| (source, app)))
            .take(MAX_APPS)
        {
            if let Ok(json) = serde_json::to_string(app) {
                entry.execute(params![stable_id(&app.target), source, json])?;
            }
        }
        let mut upsert = transaction.prepare_cached("INSERT INTO app_usage (app_id, launch_count, last_launched_at)
            VALUES (?1, ?2, ?3) ON CONFLICT(app_id) DO UPDATE SET launch_count=excluded.launch_count, last_launched_at=excluded.last_launched_at")?;
        for (id, used) in usage {
            upsert.execute(params![id, used.count, used.last])?;
        }
    }
    transaction.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_search_has_no_commands_and_plugin_hits_have_their_own_category() {
        let snapshot = Snapshot::default();
        let preferences = crate::plugins::Preferences::default();
        for keyword in ["gj", "关机", "guanji"] {
            let matches = snapshot.search(keyword, 20, &preferences);
            assert_eq!(matches[0].id, "command:shutdown");
            assert_eq!(matches[0].kind, "command");
        }
        for keyword in ["睡眠", "sleep", "sm"] {
            let matches = snapshot.search(keyword, 20, &preferences);
            assert_eq!(matches[0].id, "command:sleep");
            assert_eq!(matches[0].kind, "command");
        }
        assert!(snapshot.search("  ", 20, &preferences).is_empty());
        let results = snapshot.search("翻译", 20, &preferences);
        assert_eq!(results[0].kind, "plugin");
        assert_eq!(
            snapshot.search("剪贴板收藏", 20, &preferences)[0].id,
            "clipboard.favorites"
        );
        assert_eq!(
            snapshot.search("打开设置", 20, &preferences)[0].kind,
            "command"
        );
    }

    #[test]
    fn failed_source_keeps_cached_entries_until_successful_scan() {
        let mut sources = BTreeMap::from([("user".to_string(), vec![test_candidate()])]);
        merge(
            &mut sources,
            apps::SourceScan {
                source: "user".into(),
                complete: false,
                apps: vec![],
            },
        );
        assert_eq!(sources["user"].len(), 1);
        merge(
            &mut sources,
            apps::SourceScan {
                source: "user".into(),
                complete: true,
                apps: vec![],
            },
        );
        assert!(sources["user"].is_empty());
    }

    #[test]
    fn persists_apps_and_usage_transactionally() {
        let db = Connection::open_in_memory().unwrap();
        configure(&db).unwrap();
        let app = test_candidate();
        let id = stable_id(&app.target);
        persist(
            &db,
            &BTreeMap::from([("test".into(), vec![app])]),
            &HashMap::from([(
                id.clone(),
                Usage {
                    count: 2,
                    last: 100,
                },
            )]),
        )
        .unwrap();
        let (loaded, usage) = load(&db).unwrap();
        assert_eq!(stable_id(&loaded["test"][0].target), id);
        assert_eq!(usage[&id].count, 2);
    }

    fn test_candidate() -> Candidate {
        Candidate {
            name: "Test".into(),
            aliases: vec![],
            context: "test".into(),
            #[cfg(target_os = "macos")]
            target: Target::Bundle(b"/test.app".to_vec()),
            #[cfg(target_os = "windows")]
            target: Target::Shortcut("test.lnk".encode_utf16().collect()),
            fingerprint: "1".into(),
            identity_hint: None,
        }
    }
}
