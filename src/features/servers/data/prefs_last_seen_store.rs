//! [`LastSeenStore`] over `frust-shared-preferences`: one JSON record per endpoint under [`KEY_PREFIX`].
//! Per session: id, name, backend, status, tab names with panes' rect fractions, agent rollup; no pane text or token.
//! A corrupt or foreign record is skipped; writes are spawned off the UI thread and failures logged.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use frust::spawn_blocking;
use frust_shared_preferences::{PrefsError, SharedPreferences};
use serde_json::{Value, json};

use crate::agents::AgentSummary;
use crate::connection::{BackendVersion, ServerBackend, ServerInfo, TrustMode};
use crate::features::servers::domain::entities::{
    LastSeen, PageSnapshot, SeenServer, SessionGlimpse,
};
use crate::features::servers::domain::repositories::{
    LAST_SEEN_MAX_BYTES, LAST_SEEN_MAX_SESSIONS, LastSeenStore,
};
use crate::features::sessions::domain::entities::{
    LayoutSummary, PaneRect, PaneSummary, Session, SessionBackend, SessionStatus, TabSummary,
    ThirdMetric,
};

const KEY_PREFIX: &str = "muxr_last_seen:";

/// Bumped when the record's shape changes; an unknown version is skipped.
const VERSION: u64 = 1;

type Job = Box<dyn FnOnce(&SharedPreferences) + Send + 'static>;

/// Jobs in call order; `draining` is set while one worker owns the queue.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    draining: bool,
}

pub struct PrefsLastSeenStore {
    prefs: SharedPreferences,
    /// Off for a suite with no runtime: writes then run inline.
    background: bool,
    /// One serial write queue per store: save, remove and clear land in call order.
    queue: Arc<Mutex<Queue>>,
}

impl PrefsLastSeenStore {
    /// # Errors
    /// [`SharedPreferences::standard`]'s own contract.
    pub fn standard() -> Result<Self, PrefsError> {
        Ok(Self {
            prefs: SharedPreferences::standard()?,
            background: true,
            queue: Arc::default(),
        })
    }

    /// Writes inline: for a process-local store with no runtime behind it.
    pub fn over(prefs: SharedPreferences) -> Self {
        Self {
            prefs,
            background: false,
            queue: Arc::default(),
        }
    }

    /// Queues `job` behind every earlier one; a single blocking worker drains the queue in order.
    fn run(&self, job: impl FnOnce(&SharedPreferences) + Send + 'static) {
        let start_worker = {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            queue.jobs.push_back(Box::new(job));
            !std::mem::replace(&mut queue.draining, true)
        };
        if !start_worker {
            return;
        }
        let queue = self.queue.clone();
        let prefs = self.prefs.clone();
        let drain = move || {
            loop {
                let job = {
                    let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
                    match queue.jobs.pop_front() {
                        Some(job) => job,
                        None => {
                            queue.draining = false;
                            return;
                        }
                    }
                };
                // A panicking job loses only itself; the queue keeps draining.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&prefs)));
            }
        };
        if self.background {
            spawn_blocking(drain);
        } else {
            drain();
        }
    }
}

impl LastSeenStore for PrefsLastSeenStore {
    fn load(&self) -> LastSeen {
        let mut seen = LastSeen::new();
        for key in self.prefs.keys() {
            let Some(endpoint) = key.strip_prefix(KEY_PREFIX) else {
                continue;
            };
            let Some(record) = self
                .prefs
                .get_string(&key)
                .and_then(|raw| decode(endpoint, &raw))
            else {
                continue;
            };
            seen.insert(endpoint.to_string(), record);
        }
        seen
    }

    fn save(&self, endpoint: &str, seen: &SeenServer) {
        let Some(payload) = encode(seen) else {
            return;
        };
        let key = format!("{KEY_PREFIX}{endpoint}");
        self.run(move |prefs| {
            if let Err(err) = prefs.set_string(&key, payload) {
                log::warn!("last seen: failed to persist {key}: {err}");
            }
        });
    }

    fn remove(&self, endpoint: &str) {
        let key = format!("{KEY_PREFIX}{endpoint}");
        self.run(move |prefs| {
            if let Err(err) = prefs.remove(&key) {
                log::warn!("last seen: failed to remove {key}: {err}");
            }
        });
    }

    /// The key list is read inside the queued job, so every save queued before it is included.
    fn clear(&self) {
        self.run(|prefs| {
            for key in prefs
                .keys()
                .into_iter()
                .filter(|k| k.starts_with(KEY_PREFIX))
            {
                if let Err(err) = prefs.remove(&key) {
                    log::warn!("last seen: failed to remove {key}: {err}");
                }
            }
        });
    }
}

/// `None` for a glimpse-only entry, or when even a record with no sessions is over the byte cap.
pub(super) fn encode(seen: &SeenServer) -> Option<String> {
    let page = seen.page.as_ref()?;
    let mut sessions: Vec<Value> = page
        .sessions
        .iter()
        .take(LAST_SEEN_MAX_SESSIONS)
        .map(encode_session)
        .collect();
    loop {
        let record = json!({
            "v": VERSION,
            "at": seen.seen_at_ms,
            "ro": page.read_only,
            "info": page.info.as_ref().map(encode_info),
            "s": sessions,
        })
        .to_string();
        if record.len() <= LAST_SEEN_MAX_BYTES {
            return Some(record);
        }
        // Whole sessions only: a record is never cut mid-way.
        sessions.pop()?;
    }
}

pub(super) fn decode(endpoint: &str, raw: &str) -> Option<SeenServer> {
    let record: Value = serde_json::from_str(raw).ok()?;
    if record.get("v")?.as_u64()? != VERSION {
        return None;
    }
    let sessions = record
        .get("s")?
        .as_array()?
        .iter()
        .take(LAST_SEEN_MAX_SESSIONS)
        .map(decode_session)
        .collect::<Option<Vec<Session>>>()?;
    let info = match record.get("info")? {
        Value::Null => None,
        info => Some(decode_info(endpoint, info)?),
    };
    let page = PageSnapshot {
        sessions,
        info,
        read_only: record.get("ro")?.as_bool()?,
    };
    Some(SeenServer {
        glimpses: page.sessions.iter().map(SessionGlimpse::of).collect(),
        seen_at_ms: record.get("at")?.as_i64()?,
        page: Some(std::sync::Arc::new(page)),
    })
}

fn encode_info(info: &ServerInfo) -> Value {
    json!({
        "tls": info.tls_label,
        "trust": trust_name(info.trust_mode),
        "ver": info.version,
        "sver": info.server_version,
        "backends": info
            .backend_versions
            .iter()
            .map(|b| json!([b.backend.label(), b.version]))
            .collect::<Vec<_>>(),
    })
}

fn decode_info(endpoint: &str, info: &Value) -> Option<ServerInfo> {
    let backend_versions = info
        .get("backends")?
        .as_array()?
        .iter()
        .map(|entry| {
            let entry = entry.as_array()?;
            Some(BackendVersion {
                backend: server_backend(entry.first()?.as_str()?)?,
                version: entry.get(1)?.as_str()?.to_string(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(ServerInfo {
        endpoint: endpoint.to_string(),
        trust_mode: trust_from_name(info.get("trust")?.as_str()?)?,
        tls_label: info.get("tls")?.as_str()?.to_string(),
        version: info.get("ver")?.as_str()?.to_string(),
        latency_ms: 0,
        available_backends: backend_versions.iter().map(|b| b.backend).collect(),
        backend_versions,
        capabilities: Default::default(),
        is_read_only: false,
        server_version: info.get("sver")?.as_str()?.to_string(),
        latest_version: None,
    })
}

fn trust_name(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "system",
        TrustMode::NoVerification => "insecure",
        TrustMode::Pinned => "pinned",
    }
}

fn trust_from_name(name: &str) -> Option<TrustMode> {
    match name {
        "system" => Some(TrustMode::System),
        "insecure" => Some(TrustMode::NoVerification),
        "pinned" => Some(TrustMode::Pinned),
        _ => None,
    }
}

fn server_backend(label: &str) -> Option<ServerBackend> {
    [
        ServerBackend::Zellij,
        ServerBackend::Herdr,
        ServerBackend::Tmux,
        ServerBackend::Rex,
    ]
    .into_iter()
    .find(|backend| backend.label() == label)
}

fn session_backend(label: &str) -> Option<SessionBackend> {
    [
        SessionBackend::Zellij,
        SessionBackend::Herdr,
        SessionBackend::Tmux,
        SessionBackend::Rex,
    ]
    .into_iter()
    .find(|backend| backend.label() == label)
}

fn encode_session(session: &Session) -> Value {
    let layout = &session.layout;
    json!({
        "id": session.id,
        "n": session.name,
        "b": session.backend.label(),
        "run": session.status.is_live(),
        "age": session.age_secs,
        "bell": session.has_bell,
        "cur": session.is_current,
        "tabs": layout.tabs,
        "panes": layout.panes,
        "third": match layout.third {
            ThirdMetric::Clients(n) => json!(["c", n]),
            ThirdMetric::Spaces(n) => json!(["s", n]),
            ThirdMetric::TabsSaved(n) => json!(["t", n]),
        },
        "td": layout.tabs_detail.iter().map(encode_tab).collect::<Vec<_>>(),
        "ag": session.agents.as_ref().map(|a| json!({
            "t": a.total, "b": a.blocked, "d": a.done, "w": a.working,
            "i": a.idle, "u": a.unknown, "k": a.kinds,
        })),
    })
}

fn encode_tab(tab: &TabSummary) -> Value {
    json!({
        "i": tab.index,
        "n": tab.name,
        "f": tab.focused,
        "b": tab.has_bell,
        "p": tab.panes.iter().map(|pane| {
            pane.rect.map(|r| json!([r.x, r.y, r.w, r.h]))
        }).collect::<Vec<_>>(),
    })
}

fn decode_session(value: &Value) -> Option<Session> {
    let third = value.get("third")?.as_array()?;
    let count = u32::try_from(third.get(1)?.as_u64()?).ok()?;
    let third = match third.first()?.as_str()? {
        "c" => ThirdMetric::Clients(count),
        "s" => ThirdMetric::Spaces(count),
        "t" => ThirdMetric::TabsSaved(count),
        _ => return None,
    };
    let tabs_detail = value
        .get("td")?
        .as_array()?
        .iter()
        .map(decode_tab)
        .collect::<Option<Vec<_>>>()?;
    let agents = match value.get("ag")? {
        Value::Null => None,
        a => Some(AgentSummary {
            total: u32_of(a, "t")?,
            blocked: u32_of(a, "b")?,
            done: u32_of(a, "d")?,
            working: u32_of(a, "w")?,
            idle: u32_of(a, "i")?,
            unknown: u32_of(a, "u")?,
            kinds: a
                .get("k")?
                .as_array()?
                .iter()
                .map(|kind| kind.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?,
        }),
    };
    Some(Session {
        id: value.get("id")?.as_str()?.to_string(),
        name: value.get("n")?.as_str()?.to_string(),
        status: if value.get("run")?.as_bool()? {
            SessionStatus::Running
        } else {
            SessionStatus::Resurrectible
        },
        backend: session_backend(value.get("b")?.as_str()?)?,
        age_secs: value.get("age")?.as_u64()?,
        has_bell: value.get("bell")?.as_bool()?,
        is_current: value.get("cur")?.as_bool()?,
        layout: LayoutSummary {
            tabs: u32_of(value, "tabs")?,
            panes: u32_of(value, "panes")?,
            third,
            preview: Vec::new(),
            tabs_detail,
            space: None,
        },
        agents,
    })
}

fn u32_of(value: &Value, key: &str) -> Option<u32> {
    u32::try_from(value.get(key)?.as_u64()?).ok()
}

fn decode_tab(value: &Value) -> Option<TabSummary> {
    let panes = value
        .get("p")?
        .as_array()?
        .iter()
        .enumerate()
        .map(|(position, rect)| {
            Some(PaneSummary {
                id: u32::try_from(position).ok()?,
                title: String::new(),
                cwd: None,
                focused: false,
                floating: false,
                exited: false,
                rect: match rect {
                    Value::Null => None,
                    rect => {
                        let rect = rect.as_array()?;
                        let at = |i: usize| rect.get(i)?.as_f64().map(|v| v as f32);
                        Some(PaneRect {
                            x: at(0)?,
                            y: at(1)?,
                            w: at(2)?,
                            h: at(3)?,
                        })
                    }
                },
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(TabSummary {
        index: u32_of(value, "i")?,
        name: value.get("n")?.as_str()?.to_string(),
        focused: value.get("f")?.as_bool()?,
        has_bell: value.get("b")?.as_bool()?,
        panes,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn session(n: usize) -> Session {
        Session {
            id: format!("id-{n}"),
            name: format!("work-{n}"),
            status: SessionStatus::Running,
            backend: SessionBackend::Herdr,
            age_secs: 90,
            has_bell: n.is_multiple_of(2),
            is_current: n == 0,
            layout: LayoutSummary {
                tabs: 2,
                panes: 3,
                third: ThirdMetric::Spaces(1),
                preview: Vec::new(),
                tabs_detail: vec![
                    TabSummary {
                        index: 0,
                        name: "editor".to_string(),
                        focused: true,
                        has_bell: false,
                        panes: vec![
                            PaneSummary {
                                id: 0,
                                title: String::new(),
                                cwd: None,
                                focused: false,
                                floating: false,
                                exited: false,
                                rect: Some(PaneRect {
                                    x: 0.0,
                                    y: 0.0,
                                    w: 0.6,
                                    h: 1.0,
                                }),
                            },
                            PaneSummary {
                                id: 1,
                                title: String::new(),
                                cwd: None,
                                focused: false,
                                floating: false,
                                exited: false,
                                rect: None,
                            },
                        ],
                    },
                    TabSummary {
                        index: 1,
                        name: "logs".to_string(),
                        focused: false,
                        has_bell: true,
                        panes: Vec::new(),
                    },
                ],
                space: None,
            },
            agents: (n.is_multiple_of(3)).then(|| AgentSummary {
                total: 3,
                blocked: 1,
                done: 0,
                working: 1,
                idle: 1,
                unknown: 0,
                kinds: vec!["claude".to_string()],
            }),
        }
    }

    fn info() -> ServerInfo {
        ServerInfo {
            endpoint: "rig:7777".to_string(),
            trust_mode: TrustMode::Pinned,
            tls_label: "pinned".to_string(),
            version: "0.5.8".to_string(),
            latency_ms: 0,
            backend_versions: vec![BackendVersion {
                backend: ServerBackend::Herdr,
                version: "0.9.0".to_string(),
            }],
            available_backends: vec![ServerBackend::Herdr],
            capabilities: Default::default(),
            is_read_only: false,
            server_version: "0.5.8".to_string(),
            latest_version: None,
        }
    }

    pub(super) fn seen(count: usize) -> SeenServer {
        let page = PageSnapshot {
            sessions: (0..count).map(session).collect(),
            info: Some(info()),
            read_only: true,
        };
        SeenServer {
            glimpses: page.sessions.iter().map(SessionGlimpse::of).collect(),
            seen_at_ms: 1_700_000_000_000,
            page: Some(Arc::new(page)),
        }
    }

    fn store() -> PrefsLastSeenStore {
        PrefsLastSeenStore::over(SharedPreferences::in_memory())
    }

    #[test]
    fn a_snapshot_survives_a_round_trip() {
        let original = seen(4);
        let raw = encode(&original).expect("encodes");
        assert_eq!(decode("rig:7777", &raw), Some(original));
    }

    #[test]
    fn no_pane_text_or_secret_is_written() {
        let mut original = seen(1);
        let page = Arc::make_mut(original.page.as_mut().unwrap());
        page.sessions[0].layout.tabs_detail[0].panes[0].title = "secret-title".to_string();
        page.sessions[0].layout.tabs_detail[0].panes[0].cwd = Some("/home/secret".to_string());
        let raw = encode(&original).unwrap();
        assert!(!raw.contains("secret"), "{raw}");
    }

    #[test]
    fn a_glimpse_only_entry_is_not_stored() {
        let mut original = seen(1);
        original.page = None;
        assert_eq!(encode(&original), None);
    }

    #[test]
    fn at_most_forty_sessions_are_kept() {
        let raw = encode(&seen(LAST_SEEN_MAX_SESSIONS + 10)).unwrap();
        let back = decode("rig:7777", &raw).unwrap();
        assert_eq!(back.page.unwrap().sessions.len(), LAST_SEEN_MAX_SESSIONS);
    }

    #[test]
    fn an_oversized_record_sheds_whole_trailing_sessions() {
        let mut big = seen(LAST_SEEN_MAX_SESSIONS);
        let page = Arc::make_mut(big.page.as_mut().unwrap());
        for session in &mut page.sessions {
            session.name = "n".repeat(900);
        }
        let raw = encode(&big).unwrap();
        assert!(raw.len() <= LAST_SEEN_MAX_BYTES);
        let kept = decode("rig:7777", &raw)
            .unwrap()
            .page
            .unwrap()
            .sessions
            .clone();
        assert!(!kept.is_empty() && kept.len() < LAST_SEEN_MAX_SESSIONS);
        assert_eq!(kept, big.page.unwrap().sessions[..kept.len()]);
    }

    #[test]
    fn the_store_round_trips_and_forgets() {
        let store = store();
        store.save("rig:7777", &seen(2));
        store.save("other:1", &seen(1));
        let loaded = store.load();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded["rig:7777"], seen(2));
        store.remove("other:1");
        assert_eq!(store.load().len(), 1);
        store.clear();
        assert!(store.load().is_empty());
    }

    #[test]
    fn a_corrupt_store_loads_empty() {
        let prefs = SharedPreferences::in_memory();
        prefs
            .set_string("muxr_last_seen:rig:7777", "{not json")
            .unwrap();
        prefs
            .set_string("muxr_last_seen:b:1", r#"{"v":99,"s":[]}"#)
            .unwrap();
        prefs.set_string("muxr_last_seen:c:1", "[]").unwrap();
        assert!(PrefsLastSeenStore::over(prefs).load().is_empty());
    }

    #[test]
    fn writes_land_in_call_order_and_clear_takes_every_earlier_save() {
        let store = store();
        store.save("a:1", &seen(1));
        store.save("a:1", &seen(2));
        assert_eq!(store.load()["a:1"].page.as_ref().unwrap().sessions.len(), 2);
        store.remove("a:1");
        store.save("a:1", &seen(3));
        store.save("b:1", &seen(1));
        store.clear();
        store.save("c:1", &seen(1));
        let loaded = store.load();
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["c:1"]);
    }

    #[test]
    fn queued_jobs_run_in_order_behind_a_running_worker() {
        let store = store();
        // A job enqueued from inside a running job runs after it, never before.
        let order = Arc::new(Mutex::new(Vec::new()));
        let queue = store.queue.clone();
        let o = order.clone();
        store.run(move |_| {
            let o2 = o.clone();
            queue
                .lock()
                .unwrap()
                .jobs
                .push_back(Box::new(move |_| o2.lock().unwrap().push(2)));
            o.lock().unwrap().push(1);
        });
        assert_eq!(*order.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn a_panicking_job_does_not_wedge_the_queue() {
        let store = store();
        store.run(|_| panic!("job failure"));
        assert!(!store.queue.lock().unwrap().draining);
        store.save("a:1", &seen(1));
        assert!(store.load().contains_key("a:1"));
    }

    #[test]
    fn clear_leaves_unrelated_keys() {
        let prefs = SharedPreferences::in_memory();
        prefs.set_string("zelli_saved_servers", "[]").unwrap();
        let store = PrefsLastSeenStore::over(prefs.clone());
        store.save("rig:7777", &seen(1));
        store.clear();
        assert!(store.load().is_empty());
        assert!(prefs.contains("zelli_saved_servers"));
    }
}
