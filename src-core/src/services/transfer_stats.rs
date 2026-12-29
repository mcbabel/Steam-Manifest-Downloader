use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::diag::count_bucket;

#[derive(Clone, Debug, Default)]
pub struct TransferStats(Arc<Mutex<Stats>>);

#[derive(Debug, Default)]
struct Stats {
    running: bool,
    paused: bool,
    limited: bool,
    active_since: Option<Instant>,
    elapsed: Duration,
    requests: usize,
    last_data: Option<Instant>,
    longest: Duration,
    stalls: usize,
    bytes: u64,
    depot_bytes: u64,
    retries: usize,
    timeouts: usize,
    progress: Option<u64>,
}

impl Stats {
    fn close_gap(&mut self, now: Instant) {
        if let Some(last) = self.last_data.take() {
            let gap = now.saturating_duration_since(last);
            self.longest = self.longest.max(gap);
            if gap.as_secs() >= 10 {
                self.stalls += 1;
            }
        }
    }

    fn clock(&mut self, now: Instant) {
        if self.running && !self.paused {
            self.active_since.get_or_insert(now);
            if self.requests > 0 {
                self.last_data.get_or_insert(now);
            }
        } else {
            if let Some(start) = self.active_since.take() {
                self.elapsed += now.saturating_duration_since(start);
            }
            self.close_gap(now);
        }
    }

    fn append(&self, out: &mut Value, now: Instant) {
        if self.progress.is_none() {
            return;
        }
        let elapsed = self.elapsed
            + self
                .active_since
                .map(|s| now.saturating_duration_since(s))
                .unwrap_or_default();
        let gap = self
            .last_data
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();
        let stalls = self.stalls + usize::from(gap.as_secs() >= 10);
        out["network_stalls"] = json!(count_bucket(stalls));
        out["network_idle_max"] = json!(match self.longest.max(gap).as_secs() {
            0..=4 => "<5s",
            5..=9 => "5-10s",
            10..=14 => "10-15s",
            15..=29 => "15-30s",
            _ => "30s+",
        });
        out["chunk_retries"] = json!(count_bucket(self.retries));
        out["chunk_timeouts"] = json!(count_bucket(self.timeouts));
        out["speed_limited"] = json!(self.limited);
        out["depot_progress"] = json!(match self.progress {
            Some(0) => "0",
            Some(1..=24) => "1-24",
            Some(25..=49) => "25-49",
            Some(50..=74) => "50-74",
            Some(75..=99) => "75-99",
            _ => "100",
        });
        if elapsed.as_secs() >= 2 {
            let rate = self.bytes as f64 / elapsed.as_secs_f64() / 1048576.0;
            out["network_mib_s"] = json!(match rate {
                _ if self.bytes == 0 => "no_data",
                r if r < 0.25 => "<0.25",
                r if r < 1.0 => "0.25-1",
                r if r < 5.0 => "1-5",
                r if r < 20.0 => "5-20",
                r if r < 50.0 => "20-50",
                r if r < 100.0 => "50-100",
                _ => "100+",
            });
        }
    }
}

impl TransferStats {
    fn lock(&self) -> std::sync::MutexGuard<'_, Stats> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn begin(&self, percent: u64) {
        let mut s = self.lock();
        s.progress = Some(percent);
        s.depot_bytes = 0;
        s.running = true;
        s.clock(Instant::now());
    }

    pub(crate) fn end(&self) {
        let mut s = self.lock();
        s.running = false;
        s.clock(Instant::now());
    }

    pub(crate) fn pause(&self, paused: bool) {
        let mut s = self.lock();
        s.paused = paused;
        s.clock(Instant::now());
    }

    pub(crate) fn progress(&self, percent: u64) -> u64 {
        let mut s = self.lock();
        s.progress = Some(percent);
        s.depot_bytes
    }

    pub(crate) fn depot_bytes(&self) -> u64 {
        self.lock().depot_bytes
    }

    pub(crate) fn request(&self) -> Request<'_> {
        let mut s = self.lock();
        s.requests += 1;
        s.clock(Instant::now());
        Request(self)
    }

    pub(crate) fn limited(&self) {
        self.lock().limited = true;
    }

    pub(crate) fn retry(&self) {
        self.lock().retries += 1;
    }

    pub(crate) fn append(&self, out: &mut Value) {
        self.lock().append(out, Instant::now());
    }
}

pub(crate) struct Request<'a>(&'a TransferStats);

impl Request<'_> {
    pub(crate) fn received(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut s = self.0.lock();
        s.depot_bytes += bytes as u64;
        if s.active_since.is_some() {
            let now = Instant::now();
            s.close_gap(now);
            s.last_data = Some(now);
            s.bytes += bytes as u64;
        }
    }

    pub(crate) fn timeout(&self) {
        self.0.lock().timeouts += 1;
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.requests -= 1;
        if s.requests == 0 {
            s.close_gap(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outstanding_requests_can_stall_and_pauses_stop_both_clocks() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut stats = Stats::default();
        let mut event = json!({});
        stats.append(&mut event, start);
        assert_eq!(event, json!({}));
        stats.running = true;
        stats.progress = Some(49);
        stats.clock(start);
        stats.requests = 3;
        stats.clock(at(30));
        stats.paused = true;
        stats.clock(at(34));
        stats.paused = false;
        stats.clock(at(134));
        stats.bytes = 8 * 1024 * 1024;
        stats.append(&mut event, at(144));
        assert_eq!(event["network_stalls"], "1");
        assert_eq!(event["network_idle_max"], "10-15s");
        assert_eq!(event["depot_progress"], "25-49");
        assert_eq!(event["network_mib_s"], "<0.25");
        assert_eq!(stats.elapsed.as_secs(), 34);
        stats.running = false;
        stats.clock(at(151));
        stats.append(&mut event, at(300));
        assert_eq!(event["network_idle_max"], "15-30s");
        assert_eq!(event["network_stalls"], "1");
        assert_eq!(stats.elapsed.as_secs(), 51);
    }

    #[test]
    fn concurrency_counts_one_gap_and_retries_survive_depot_changes() {
        let stats = TransferStats::default();
        stats.begin(0);
        let one = stats.request();
        let two = stats.request();
        stats.lock().last_data = Some(Instant::now() - Duration::from_secs(12));
        one.timeout();
        drop(one);
        two.received(5000);
        drop(two);
        stats.retry();
        stats.limited();
        stats.end();
        stats.begin(0);
        assert_eq!(stats.depot_bytes(), 0);
        let mut event = json!({});
        stats.append(&mut event);
        assert_eq!(event["network_stalls"], "1");
        assert_eq!(event["chunk_timeouts"], "1");
        assert_eq!(event["chunk_retries"], "1");
        assert_eq!(event["speed_limited"], true);
        assert_eq!(event["depot_progress"], "0");
        assert!(event.get("network_mib_s").is_none());
        assert!(!event.to_string().contains("5000"));
    }

    #[test]
    fn reports_no_data_separately_and_never_sends_an_exact_rate() {
        let stats = TransferStats::default();
        stats.begin(0);
        let mut event = json!({});
        stats.lock().active_since = Some(Instant::now() - Duration::from_secs(4));
        stats.append(&mut event);
        assert_eq!(event["network_mib_s"], "no_data");
        let active = stats.request();
        active.received(12 * 1024 * 1024);
        stats.progress(89);
        stats.append(&mut event);
        assert_eq!(event["network_mib_s"], "1-5");
        assert_eq!(event["depot_progress"], "75-99");
        assert_eq!(event["network_stalls"], "0");
    }
}
