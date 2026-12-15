use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub const GRID_SIZE: u8 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub seq: u64,
    pub x: u8,
    pub y: u8,
    pub emitted_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetView {
    pub seq: u64,
    pub x: u8,
    pub y: u8,
}

impl From<Target> for TargetView {
    fn from(t: Target) -> Self {
        Self {
            seq: t.seq,
            x: t.x,
            y: t.y,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickResult {
    Hit {
        seq: u64,
        reaction_ns: u64,
        next: Target,
    },
    Miss {
        expected_seq: u64,
        got: (u8, u8),
    },
}

pub type TargetChangeHook = Arc<dyn Fn(&Target) + Send + Sync>;

#[derive(Debug, Clone)]
struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    fn next_coord(&mut self, avoid: Option<(u8, u8)>) -> (u8, u8) {
        loop {
            let v = self.next_u64();
            let x = (v % u64::from(GRID_SIZE)) as u8;
            let y = ((v >> 8) % u64::from(GRID_SIZE)) as u8;
            if avoid != Some((x, y)) {
                return (x, y);
            }
        }
    }
}

struct EngineState {
    rng: XorShift64,
    current: Target,
    hits: u64,
    misses: u64,
    on_change: Option<TargetChangeHook>,
}

#[derive(Clone)]
pub struct SquareEngine {
    inner: Arc<Mutex<EngineState>>,
}

impl std::fmt::Debug for SquareEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SquareEngine").finish_non_exhaustive()
    }
}

impl SquareEngine {
    pub fn new(seed: u64) -> Self {
        let mut rng = XorShift64::new(seed);
        let (x, y) = rng.next_coord(None);
        let current = Target {
            seq: 1,
            x,
            y,
            emitted_at: Instant::now(),
        };
        Self {
            inner: Arc::new(Mutex::new(EngineState {
                rng,
                current,
                hits: 0,
                misses: 0,
                on_change: None,
            })),
        }
    }

    pub fn set_on_change(&self, hook: TargetChangeHook) {
        let mut state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        state.on_change = Some(hook);
    }

    pub fn current_target(&self) -> Target {
        let state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        state.current
    }

    pub fn counts(&self) -> (u64, u64) {
        let state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        (state.hits, state.misses)
    }

    pub fn click(&self, x: u8, y: u8) -> ClickResult {
        let (res, hook, next_target) = {
            let mut state = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let cur = state.current;
            if cur.x == x && cur.y == y {
                let now = Instant::now();
                let reaction_ns = now
                    .saturating_duration_since(cur.emitted_at)
                    .as_nanos()
                    .min(u128::from(u64::MAX)) as u64;
                let (nx, ny) = state.rng.next_coord(Some((cur.x, cur.y)));
                let next = Target {
                    seq: cur.seq.saturating_add(1),
                    x: nx,
                    y: ny,
                    emitted_at: now,
                };
                state.current = next;
                state.hits = state.hits.saturating_add(1);
                (
                    ClickResult::Hit {
                        seq: cur.seq,
                        reaction_ns,
                        next,
                    },
                    state.on_change.clone(),
                    Some(next),
                )
            } else {
                state.misses = state.misses.saturating_add(1);
                (
                    ClickResult::Miss {
                        expected_seq: cur.seq,
                        got: (x, y),
                    },
                    None,
                    None,
                )
            }
        };

        if let (Some(hook), Some(next)) = (hook, next_target) {
            hook(&next);
        }
        res
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub count: usize,
    pub mean_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}

impl Stats {
    pub fn from_nanos(mut samples: Vec<u64>) -> Self {
        if samples.is_empty() {
            return Self {
                count: 0,
                mean_us: 0.0,
                p50_us: 0.0,
                p95_us: 0.0,
                p99_us: 0.0,
                mean_ms: 0.0,
                p50_ms: 0.0,
                p95_ms: 0.0,
                p99_ms: 0.0,
            };
        }
        samples.sort_unstable();
        let count = samples.len();
        let sum: u128 = samples.iter().map(|&v| u128::from(v)).sum();
        let mean_ns = (sum as f64) / (count as f64);
        let p50_ns = percentile_sorted(&samples, 0.50) as f64;
        let p95_ns = percentile_sorted(&samples, 0.95) as f64;
        let p99_ns = percentile_sorted(&samples, 0.99) as f64;

        Self {
            count,
            mean_us: mean_ns / 1_000.0,
            p50_us: p50_ns / 1_000.0,
            p95_us: p95_ns / 1_000.0,
            p99_us: p99_ns / 1_000.0,
            mean_ms: mean_ns / 1_000_000.0,
            p50_ms: p50_ns / 1_000_000.0,
            p95_ms: p95_ns / 1_000_000.0,
            p99_ms: p99_ns / 1_000_000.0,
        }
    }
}

fn percentile_sorted(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * q).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_sequence_and_hit_miss() {
        let e1 = SquareEngine::new(42);
        let e2 = SquareEngine::new(42);
        assert_eq!(e1.current_target().x, e2.current_target().x);
        assert_eq!(e1.current_target().y, e2.current_target().y);

        let t1 = e1.current_target();
        let miss = e1.click((t1.x + 1) % GRID_SIZE, t1.y);
        assert!(matches!(
            miss,
            ClickResult::Miss {
                expected_seq: 1,
                ..
            }
        ));

        let hit = e1.click(t1.x, t1.y);
        match hit {
            ClickResult::Hit { seq, next, .. } => {
                assert_eq!(seq, 1);
                assert_eq!(next.seq, 2);
                assert_ne!((next.x, next.y), (t1.x, t1.y));
            }
            ClickResult::Miss { .. } => panic!("expected hit"),
        }
    }

    #[test]
    fn stats_computes_percentiles() {
        let samples = (1..=100).map(|v| v * 1_000).collect();
        let stats = Stats::from_nanos(samples);
        assert_eq!(stats.count, 100);
        assert!((stats.mean_us - 50.5).abs() < 0.01);
        assert!((stats.p50_us - 50.0).abs() < 1.01);
        assert!((stats.p95_us - 95.0).abs() < 1.01);
        assert!((stats.p99_us - 99.0).abs() < 1.01);
    }
}
