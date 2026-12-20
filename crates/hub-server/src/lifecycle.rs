use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const RELOAD: Duration = Duration::from_secs(30);
const MISSED: Duration = Duration::from_secs(300);

pub struct Lifecycle {
    tabs: HashMap<String, Instant>,
    last_close: Option<Instant>,
    interaction: Instant,
    idle: Option<Duration>,
    registered: bool,
}

impl Lifecycle {
    pub fn new(now: Instant, idle: Option<Duration>) -> Self {
        Self {
            tabs: HashMap::new(),
            last_close: None,
            interaction: now,
            idle,
            registered: false,
        }
    }

    pub fn interact(&mut self, now: Instant) {
        self.interaction = now;
    }

    // Reopening during the reload grace should give the new tab a full
    // exchange window even if the last tab closed 29 seconds ago.
    pub fn opening(&mut self, now: Instant) {
        self.interact(now);
        if self.last_close.is_some() {
            self.last_close = Some(now);
        }
    }

    pub fn heartbeat(&mut self, tab: String, now: Instant) {
        self.registered = true;
        self.tabs.insert(tab, now);
        self.last_close = None;
    }

    pub fn close(&mut self, tab: &str, now: Instant) {
        if self.tabs.remove(tab).is_some() && self.tabs.is_empty() {
            self.last_close = Some(now);
        }
    }

    pub fn expired(&mut self, now: Instant) -> bool {
        self.tabs
            .retain(|_, seen| now.duration_since(*seen) < MISSED);
        let Some(idle) = self.idle else { return false };
        now.duration_since(self.interaction) >= idle
            || (self.registered
                && self.tabs.is_empty()
                && self
                    .last_close
                    .is_none_or(|at| now.duration_since(at) >= RELOAD))
    }
}

#[test]
fn close_reload_missed_and_idle_are_independent() {
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let mut life = Lifecycle::new(start, Some(Duration::from_secs(900)));
    life.heartbeat("a".into(), start);
    life.heartbeat("b".into(), start);
    life.close("a", at(1));
    assert!(!life.expired(at(31)));
    life.close("b", at(32));
    assert!(!life.expired(at(61)));
    assert!(life.expired(at(62)));
    life.heartbeat("reload".into(), at(62));
    assert!(!life.expired(at(361)));
    assert!(life.expired(at(362)));
    life.interact(at(400));
    for s in (400..=1300).step_by(30) {
        life.heartbeat("active".into(), at(s));
        assert_eq!(life.expired(at(s)), s == 1300);
    }
}

#[test]
fn opening_again_during_reload_grace_and_keep_alive() {
    let now = Instant::now();
    let mut life = Lifecycle::new(now, Some(Duration::from_secs(900)));
    life.heartbeat("one".into(), now);
    life.close("one", now);
    life.opening(now + Duration::from_secs(29));
    assert!(!life.expired(now + Duration::from_secs(30)));
    assert!(life.expired(now + Duration::from_secs(59)));
    let mut persistent = Lifecycle::new(now, None);
    persistent.heartbeat("one".into(), now);
    assert!(!persistent.expired(now + Duration::from_secs(1800)));
}
