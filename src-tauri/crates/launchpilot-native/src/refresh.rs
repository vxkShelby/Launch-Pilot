//! Concurrent per-launcher refresh with numbered requests and a
//! per-provider timeout: the native port of `loadGames` / `fetchLauncher` /
//! `retryLane` in src/main.ts. No UI code here, so it is unit-tested.
//!
//! One thread per launcher per pass (the Tauri app used one `spawn_blocking`
//! task per launcher the same way). A provider that hangs past the timeout is
//! reported as failed; its thread keeps running until the provider returns,
//! and its late answer is dropped (same as the web UI's `withTimeout`).
//!
//! A panicking provider ends the process: the release profile is
//! `panic = "abort"`, so there is nothing to catch (review r7 M8); the panic
//! hook in main.rs logs it and shows the fatal-error box.

use launchpilot_core::commands::ProviderResult;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Same limit as `PROVIDER_TIMEOUT_MS` in main.ts.
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(60);

/// Wall-clock unix milliseconds, for "data from" / persisted snapshots.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct LastGood {
    pub result: ProviderResult,
    pub checked_at: u64,
}

#[derive(Clone, Debug)]
pub enum Lane {
    Loading,
    /// Launcher not installed: the lane is not shown.
    Absent,
    Ok {
        result: ProviderResult,
        checked_at: u64,
    },
    /// `last` = the last good read, kept on screen marked as old.
    Error {
        name: String,
        message: String,
        failed_at: u64,
        retrying: bool,
        last: Option<LastGood>,
    },
}

impl Lane {
    /// The good read this lane shows, also an old one kept after a failed check.
    pub fn result(&self) -> Option<&ProviderResult> {
        match self {
            Lane::Ok { result, .. } => Some(result),
            Lane::Error { last: Some(l), .. } => Some(&l.result),
            _ => None,
        }
    }

    pub fn result_mut(&mut self) -> Option<&mut ProviderResult> {
        match self {
            Lane::Ok { result, .. } => Some(result),
            Lane::Error { last: Some(l), .. } => Some(&mut l.result),
            _ => None,
        }
    }

    /// Keep the last good list on screen (marked as old) instead of dropping
    /// it: a new error inherits `prev`'s good data (main.ts `setLane`).
    pub fn inherit_last(self, prev: Option<&Lane>) -> Lane {
        match self {
            Lane::Error {
                name,
                message,
                failed_at,
                retrying,
                last: None,
            } => {
                let last = match prev {
                    Some(Lane::Ok { result, checked_at }) => Some(LastGood {
                        result: result.clone(),
                        checked_at: *checked_at,
                    }),
                    Some(Lane::Error { last, .. }) => last.clone(),
                    _ => None,
                };
                Lane::Error {
                    name,
                    message,
                    failed_at,
                    retrying,
                    last,
                }
            }
            other => other,
        }
    }
}

type Fetch = Arc<dyn Fn(&str) -> Option<ProviderResult> + Send + Sync>;

struct Answer {
    /// Number of the request this answers.
    req: u64,
    id: String,
    /// Err = the worker thread could not be started.
    result: Result<Option<ProviderResult>, String>,
}

/// What `poll` reports to the UI.
#[derive(Debug, Default)]
pub struct Polled {
    pub lanes: Vec<(String, Lane)>,
    /// A full pass (not a single-lane retry) just finished.
    pub pass_done: bool,
    /// A single-lane retry just finished.
    pub retry_done: bool,
}

pub struct Refresher {
    last_req: u64,
    running: bool,
    retrying: bool,
    queued: bool,
    /// Launcher id -> (asked at, request number). Every read gets its own
    /// number, so a timed-out read that returns during a later retry is not
    /// taken for the retry's answer.
    waiting: HashMap<String, (Instant, u64)>,
    pub settled: usize,
    pub total: usize,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    fetch: Fetch,
    timeout: Duration,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Refresher {
    /// `wake` is called from a worker thread after each answer (repaint request).
    pub fn new(fetch: Fetch, timeout: Duration, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = channel();
        Refresher {
            last_req: 0,
            running: false,
            retrying: false,
            queued: false,
            waiting: HashMap::new(),
            settled: 0,
            total: 0,
            tx,
            rx,
            fetch,
            timeout,
            wake,
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// A pass or a retry is in flight: `start_pass` would only queue.
    pub fn busy(&self) -> bool {
        self.running || self.retrying
    }

    fn spawn(&mut self, id: &str) {
        self.last_req += 1;
        let req = self.last_req;
        self.waiting.insert(id.to_string(), (Instant::now(), req));
        let (tx, fetch, wake, id, failed_id) = (
            self.tx.clone(),
            self.fetch.clone(),
            self.wake.clone(),
            id.to_string(),
            id.to_string(),
        );
        let spawned = std::thread::Builder::new().name(format!("provider-{id}")).spawn(move || {
            let result = Ok(fetch(&id));
            let _ = tx.send(Answer { req, id, result });
            wake();
        });
        if let Err(e) = spawned {
            // Reported through the normal path so the lane does not stay "Checking…".
            let _ = self.tx.send(Answer {
                req,
                id: failed_id,
                result: Err(format!("could not start a worker thread: {e}")),
            });
        }
    }

    /// Starts a pass over `ids`, or queues one trailing pass while `busy`.
    pub fn start_pass(&mut self, ids: &[String]) {
        if self.busy() {
            self.queued = true;
            return;
        }
        self.queued = false;
        self.running = true;
        self.waiting.clear();
        self.settled = 0;
        self.total = ids.len();
        for id in ids {
            self.spawn(id);
        }
    }

    /// Re-reads one lane; ignored while a pass runs (that pass re-reads it).
    /// Returns false when ignored.
    pub fn retry(&mut self, id: &str) -> bool {
        if self.running || self.waiting.contains_key(id) {
            return false;
        }
        self.retrying = true;
        self.spawn(id);
        true
    }

    /// Takes a queued trailing pass request (the caller starts it with fresh ids).
    pub fn take_queued(&mut self) -> bool {
        std::mem::take(&mut self.queued)
    }

    /// Drains answers and timeouts. An answer to anything but the lane's current
    /// request (an older pass, a read that already timed out) is dropped.
    pub fn poll(&mut self) -> Polled {
        let mut out = Polled::default();
        while let Ok(a) = self.rx.try_recv() {
            if self.waiting.get(&a.id).is_none_or(|(_, req)| *req != a.req) {
                continue;
            }
            self.waiting.remove(&a.id);
            self.settled += 1;
            let lane = match a.result {
                Ok(None) => Lane::Absent,
                Ok(Some(r)) => match r.error.clone() {
                    // A failed read is not "no games": say so.
                    Some(message) => Lane::Error {
                        name: r.name.to_string(),
                        message,
                        failed_at: now_ms(),
                        retrying: false,
                        last: None,
                    },
                    None => Lane::Ok {
                        result: r,
                        checked_at: now_ms(),
                    },
                },
                Err(message) => Lane::Error {
                    name: a.id.clone(),
                    message,
                    failed_at: now_ms(),
                    retrying: false,
                    last: None,
                },
            };
            out.lanes.push((a.id, lane));
        }
        let expired: Vec<String> = self
            .waiting
            .iter()
            .filter(|(_, (t, _))| t.elapsed() >= self.timeout)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.waiting.remove(&id);
            self.settled += 1;
            let message = format!("timed out after {} s", self.timeout.as_secs());
            out.lanes.push((
                id.clone(),
                Lane::Error {
                    name: id,
                    message,
                    failed_at: now_ms(),
                    retrying: false,
                    last: None,
                },
            ));
        }
        if self.waiting.is_empty() {
            if self.running {
                self.running = false;
                out.pass_done = true;
            }
            if self.retrying {
                self.retrying = false;
                out.retry_done = true;
            }
        }
        out
    }

    /// Time until the next timeout check is due (for repaint scheduling).
    pub fn next_deadline(&self) -> Option<Duration> {
        self.waiting.values().map(|(t, _)| self.timeout.saturating_sub(t.elapsed())).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launchpilot_core::commands::ProviderResult;

    fn result(id: &'static str, error: Option<&str>) -> ProviderResult {
        ProviderResult {
            id,
            name: id,
            games: vec![],
            running: Some(false),
            can_launch: false,
            can_update: true,
            error: error.map(Into::into),
            notice: None,
        }
    }

    fn wait_for(r: &mut Refresher, mut done: impl FnMut(&Polled) -> bool) -> Vec<(String, Lane)> {
        let mut all = Vec::new();
        for _ in 0..4000 {
            let p = r.poll();
            let stop = done(&p);
            all.extend(p.lanes);
            if stop {
                return all;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("refresh did not finish");
    }

    #[test]
    fn a_pass_reads_every_launcher_concurrently_and_classifies_results() {
        let fetch: Fetch = Arc::new(|id: &str| match id {
            "a" => Some(result("a", None)),
            "b" => Some(result("b", Some("config locked"))),
            _ => None,
        });
        let mut r = Refresher::new(fetch, Duration::from_secs(5), Arc::new(|| {}));
        r.start_pass(&["a".into(), "b".into(), "c".into()]);
        let lanes = wait_for(&mut r, |p| p.pass_done);
        let get = |id: &str| lanes.iter().find(|(i, _)| i == id).map(|(_, l)| l.clone()).unwrap();
        assert!(matches!(get("a"), Lane::Ok { .. }));
        assert!(matches!(get("b"), Lane::Error { ref message, .. } if message == "config locked"));
        assert!(matches!(get("c"), Lane::Absent));
        assert!(!r.running());
    }

    #[test]
    fn a_hung_provider_times_out_and_its_late_answer_is_dropped() {
        let fetch: Fetch = Arc::new(|id: &str| {
            if id == "slow" {
                std::thread::sleep(Duration::from_millis(300));
            }
            Some(result(if id == "slow" { "slow" } else { "fast" }, None))
        });
        let mut r = Refresher::new(fetch, Duration::from_millis(100), Arc::new(|| {}));
        r.start_pass(&["slow".into(), "fast".into()]);
        let lanes = wait_for(&mut r, |p| p.pass_done);
        let slow = lanes.iter().find(|(i, _)| i == "slow").unwrap();
        assert!(matches!(&slow.1, Lane::Error { message, .. } if message == "timed out after 0 s" || message.starts_with("timed out")));
        std::thread::sleep(Duration::from_millis(400));
        assert!(r.poll().lanes.is_empty(), "late answer must be dropped");
    }

    #[test]
    fn a_refresh_during_a_pass_queues_exactly_one_more() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        let fetch: Fetch = Arc::new(move |_: &str| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            None
        });
        let mut r = Refresher::new(fetch, Duration::from_secs(5), Arc::new(|| {}));
        r.start_pass(&["a".into()]);
        r.start_pass(&["a".into()]);
        r.start_pass(&["a".into()]);
        wait_for(&mut r, |p| p.pass_done);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "no second concurrent pass");
        assert!(r.take_queued());
        assert!(!r.take_queued());
    }

    #[test]
    fn an_older_request_answer_never_overwrites_a_newer_pass() {
        let fetch: Fetch = Arc::new(|_: &str| Some(result("a", None)));
        let mut r = Refresher::new(fetch, Duration::from_secs(5), Arc::new(|| {}));
        // Simulate an answer to request 0 arriving during request 1.
        r.tx.send(Answer {
            req: 0,
            id: "a".into(),
            result: Ok(None),
        })
        .unwrap();
        r.start_pass(&["a".into()]);
        let lanes = wait_for(&mut r, |p| p.pass_done);
        assert_eq!(lanes.len(), 1);
        assert!(matches!(lanes[0].1, Lane::Ok { .. }));
    }

    /// Review r7 M3: read 1 hangs and times out, the user retries, then read 1
    /// returns. Only the retry's own answer may fill the lane.
    #[test]
    fn a_timed_out_reads_late_answer_is_not_taken_for_the_retry() {
        let (release, gate) = channel::<Option<&'static str>>();
        let gate = std::sync::Mutex::new(gate);
        // Each read takes the next released answer; the mutex keeps them in order.
        let fetch: Fetch = Arc::new(move |_: &str| Some(result("a", gate.lock().unwrap().recv().unwrap())));
        let mut r = Refresher::new(fetch, Duration::from_secs(3), Arc::new(|| {}));
        r.start_pass(&["a".into()]);
        wait_for(&mut r, |p| p.pass_done);
        assert!(r.retry("a"));
        release.send(Some("stale read")).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let lanes = r.poll().lanes;
        assert!(lanes.is_empty(), "the first read's answer must be dropped: {lanes:?}");
        assert!(r.busy(), "still waiting for the retry");
        release.send(None).unwrap();
        let lanes = wait_for(&mut r, |p| p.retry_done);
        assert!(matches!(lanes[..], [(_, Lane::Ok { .. })]), "{lanes:?}");
    }

    #[test]
    fn a_pass_requested_during_a_retry_is_queued() {
        let fetch: Fetch = Arc::new(|_: &str| None);
        let mut r = Refresher::new(fetch, Duration::from_secs(5), Arc::new(|| {}));
        assert!(r.retry("a"));
        assert!(r.busy() && !r.running());
        r.start_pass(&["a".into()]);
        wait_for(&mut r, |p| p.retry_done);
        assert!(r.take_queued());
    }

    #[test]
    fn a_failed_check_keeps_the_last_good_list() {
        let ok = Lane::Ok {
            result: result("a", None),
            checked_at: 5,
        };
        let err = Lane::Error {
            name: "a".into(),
            message: "x".into(),
            failed_at: 9,
            retrying: false,
            last: None,
        };
        let kept = err.clone().inherit_last(Some(&ok));
        assert!(matches!(&kept, Lane::Error { last: Some(l), .. } if l.checked_at == 5));
        // A second failure still carries the same last good read.
        assert!(matches!(err.inherit_last(Some(&kept)), Lane::Error { last: Some(l), .. } if l.checked_at == 5));
    }

    #[test]
    fn retry_is_ignored_while_a_pass_runs() {
        let fetch: Fetch = Arc::new(|_: &str| {
            std::thread::sleep(Duration::from_millis(20));
            None
        });
        let mut r = Refresher::new(fetch, Duration::from_secs(5), Arc::new(|| {}));
        r.start_pass(&["a".into()]);
        assert!(!r.retry("a"));
        wait_for(&mut r, |p| p.pass_done);
        assert!(r.retry("a"));
        wait_for(&mut r, |p| p.retry_done);
    }
}
