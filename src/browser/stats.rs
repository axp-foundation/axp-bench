//! Deterministic statistics and paired-repetition ordering utilities.

use serde::{Deserialize, Serialize};

/// Number of `MiB * seconds` in one `GiB * hour` (`1024.0 * 3600.0`).
pub const MIB_SECONDS_PER_GIB_HOUR: f64 = 3_686_400.0;

/// Deterministic 64-bit PRNG (SplitMix64) for reproducible shuffles, fixtures, and bootstraps.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Creates a new generator seeded with `seed`.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Generates the next pseudo-random `u64`.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Generates a uniform integer in `0..upper`. Returns `0` when `upper == 0`.
    pub fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() % (upper as u64)) as usize
    }
}

/// Shuffles `items` deterministically using Fisher-Yates seeded with `seed`.
pub fn shuffle_paired<T>(items: &mut [T], seed: u64) {
    let mut rng = SplitMix64::new(seed);
    let len = items.len();
    for i in (1..len).rev() {
        let j = rng.next_usize(i + 1);
        items.swap(i, j);
    }
}

/// Excludes the first `warmup_count` elements from `samples`.
pub fn exclude_warmups<T>(samples: &[T], warmup_count: usize) -> &[T] {
    let start = warmup_count.min(samples.len());
    &samples[start..]
}

/// Computes the arithmetic mean of `values`. Returns `None` for empty slices.
pub fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let sum: f64 = values.iter().copied().sum();
    Some(sum / (values.len() as f64))
}

/// Computes a linear-interpolated percentile in `0.0..=1.0`. Returns `None` if empty.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    percentile_sorted(&sorted, p)
}

fn percentile_sorted(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let clamped = p.clamp(0.0, 1.0);
    if sorted.len() == 1 {
        return Some(sorted[0]);
    }
    let pos = clamped * ((sorted.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - (lo as f64);
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * frac)
}

/// Computes the median (p50) of `values`. Returns `None` for empty slices.
pub fn median(values: &[f64]) -> Option<f64> {
    percentile(values, 0.5)
}

/// Computes the 95th percentile of `values`. Returns `None` for empty slices.
pub fn p95(values: &[f64]) -> Option<f64> {
    percentile(values, 0.95)
}

/// Closed confidence interval bounds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConfidenceInterval {
    /// Lower confidence bound.
    pub lower: f64,
    /// Upper confidence bound.
    pub upper: f64,
}

/// Computes a deterministic percentile bootstrap confidence interval for the mean.
pub fn bootstrap_ci(
    values: &[f64],
    iterations: usize,
    seed: u64,
    confidence: f64,
) -> Option<ConfidenceInterval> {
    if values.is_empty() || iterations == 0 {
        return None;
    }
    let n = values.len();
    let mut rng = SplitMix64::new(seed);
    let mut boot_means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut sum = 0.0;
        for _ in 0..n {
            let idx = rng.next_usize(n);
            sum += values[idx];
        }
        boot_means.push(sum / (n as f64));
    }
    boot_means.sort_by(f64::total_cmp);
    let alpha = (1.0 - confidence.clamp(0.0, 1.0)) * 0.5;
    let lower = percentile_sorted(&boot_means, alpha)?;
    let upper = percentile_sorted(&boot_means, 1.0 - alpha)?;
    Some(ConfidenceInterval { lower, upper })
}

/// Computes a deterministic 95% percentile bootstrap confidence interval for
/// the mean paired difference `(baseline_a[i] - baseline_b[i])`.
///
/// Returns `None` when either slice is empty, slice lengths differ, or
/// `resamples == 0`.
pub fn paired_bootstrap_ci(
    baseline_a: &[f64],
    baseline_b: &[f64],
    resamples: usize,
    seed: u64,
) -> Option<ConfidenceInterval> {
    if baseline_a.is_empty() || baseline_a.len() != baseline_b.len() || resamples == 0 {
        return None;
    }
    let diffs: Vec<f64> = baseline_a
        .iter()
        .zip(baseline_b.iter())
        .map(|(a, b)| a - b)
        .collect();
    bootstrap_ci(&diffs, resamples, seed, 0.95)
}

/// Computes completed tasks per `GiB * hour` from integrated memory-time (`MiB * s`).
///
/// Returns `None` when `integrated_mib_seconds` is non-positive or non-finite.
pub fn tasks_per_gib_hour(completed_tasks: u64, integrated_mib_seconds: f64) -> Option<f64> {
    if !integrated_mib_seconds.is_finite() || integrated_mib_seconds <= 0.0 {
        return None;
    }
    let gib_hours = integrated_mib_seconds / MIB_SECONDS_PER_GIB_HOUR;
    Some((completed_tasks as f64) / gib_hours)
}

/// Summary statistics for a series of benchmark measurements.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SummaryStats {
    /// Sample count included in the summary.
    pub count: usize,
    /// Arithmetic mean.
    pub mean: f64,
    /// Median (p50).
    pub median: f64,
    /// 95th percentile.
    pub p95: f64,
    /// Bootstrap 95% confidence interval for the mean.
    pub ci95: ConfidenceInterval,
}

/// Summarizes `values` with mean, median, p95, and a seeded 95% bootstrap CI.
pub fn summarize(values: &[f64], seed: u64) -> Option<SummaryStats> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    Some(SummaryStats {
        count: values.len(),
        mean: mean(values)?,
        median: percentile_sorted(&sorted, 0.5)?,
        p95: percentile_sorted(&sorted, 0.95)?,
        ci95: bootstrap_ci(values, 1000, seed, 0.95)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_paired_is_deterministic() {
        let mut a = vec!["baseline-a", "baseline-b", "baseline-c", "baseline-d"];
        let mut b = a.clone();
        shuffle_paired(&mut a, 42);
        shuffle_paired(&mut b, 42);
        assert_eq!(a, b);
        assert_ne!(
            a,
            vec!["baseline-a", "baseline-b", "baseline-c", "baseline-d"]
        );
    }

    #[test]
    fn exclude_warmups_clamps_gracefully() {
        let data = [1, 2, 3, 4, 5];
        assert_eq!(exclude_warmups(&data, 2), &[3, 4, 5]);
        assert_eq!(exclude_warmups(&data, 10), &[] as &[i32]);
    }

    #[test]
    fn mean_median_p95_basic() {
        let vals = [10.0, 20.0, 30.0, 40.0, 50.0];
        assert_eq!(mean(&vals), Some(30.0));
        assert_eq!(median(&vals), Some(30.0));
        let p = p95(&vals).unwrap();
        assert!((p - 48.0).abs() < 1e-9);
        assert_eq!(mean(&[]), None);
        assert_eq!(median(&[]), None);
        assert_eq!(p95(&[]), None);
    }

    #[test]
    fn bootstrap_ci_is_seeded_and_brackets_mean() {
        let vals = [12.0, 14.0, 15.0, 16.0, 18.0, 20.0];
        let ci1 = bootstrap_ci(&vals, 500, 99, 0.95).unwrap();
        let ci2 = bootstrap_ci(&vals, 500, 99, 0.95).unwrap();
        assert_eq!(ci1, ci2);
        let m = mean(&vals).unwrap();
        assert!(ci1.lower <= m && m <= ci1.upper);
    }

    #[test]
    fn paired_bootstrap_ci_exact_and_rejects_invalid_inputs() {
        // Constant paired difference of +5.0 must yield a degenerate [5.0, 5.0] CI.
        let a_const = [15.0, 25.0, 35.0, 45.0];
        let b_const = [10.0, 20.0, 30.0, 40.0];
        let exact = paired_bootstrap_ci(&a_const, &b_const, 500, 123).unwrap();
        assert!((exact.lower - 5.0).abs() < 1e-12);
        assert!((exact.upper - 5.0).abs() < 1e-12);

        // Non-constant paired differences must match bootstrap_ci on (a[i] - b[i]).
        let a = [12.0, 24.0, 31.0, 48.0, 55.0];
        let b = [10.0, 20.0, 30.0, 40.0, 50.0];
        let diffs = [2.0, 4.0, 1.0, 8.0, 5.0];
        let ci1 = paired_bootstrap_ci(&a, &b, 1000, 77).unwrap();
        let ci2 = paired_bootstrap_ci(&a, &b, 1000, 77).unwrap();
        assert_eq!(ci1, ci2);
        assert_eq!(ci1, bootstrap_ci(&diffs, 1000, 77, 0.95).unwrap());
        let mean_diff = mean(&diffs).unwrap();
        assert!(ci1.lower <= mean_diff && mean_diff <= ci1.upper);

        // Mismatched lengths, empty slices, and zero resamples return None.
        assert_eq!(paired_bootstrap_ci(&[1.0, 2.0], &[1.0], 500, 7), None);
        assert_eq!(paired_bootstrap_ci(&[], &[], 500, 7), None);
        assert_eq!(paired_bootstrap_ci(&a, &b, 0, 7), None);
    }

    #[test]
    fn tasks_per_gib_hour_exact() {
        // 1 task consuming exactly 1 GiB for 1 hour = 1.0 task / GiB-hour.
        let r = tasks_per_gib_hour(1, MIB_SECONDS_PER_GIB_HOUR).unwrap();
        assert!((r - 1.0).abs() < 1e-12);
        assert_eq!(tasks_per_gib_hour(1, 0.0), None);
        assert_eq!(tasks_per_gib_hour(1, -10.0), None);
        assert_eq!(tasks_per_gib_hour(1, f64::NAN), None);
    }
}
