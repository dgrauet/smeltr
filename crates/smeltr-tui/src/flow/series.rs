//! A time series that never grows past a fixed number of buckets: when it
//! is full, adjacent buckets merge pairwise and the bucket width doubles.
//! A lane can then cover a session of any length in bounded memory, at a
//! resolution that degrades gracefully instead of dropping the beginning.

use super::{SERIES_BUCKET_NS, SERIES_MAX_BUCKETS};

/// How two samples that fall in the same bucket combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// Keep the larger: a level, such as bytes allocated.
    Max,
    /// Add them: an amount, such as nanoseconds spent busy.
    Sum,
}

#[derive(Debug, Clone)]
pub struct Series {
    merge: Merge,
    bucket_ns: u64,
    /// Start of the first bucket; always a multiple of `bucket_ns`.
    origin_ns: Option<u64>,
    buckets: Vec<u64>,
}

impl Series {
    pub fn new(merge: Merge) -> Self {
        Self {
            merge,
            bucket_ns: SERIES_BUCKET_NS,
            origin_ns: None,
            buckets: Vec::new(),
        }
    }

    pub fn bucket_ns(&self) -> u64 {
        self.bucket_ns
    }

    pub fn origin_ns(&self) -> Option<u64> {
        self.origin_ns
    }

    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Records `value` at `ts_ns`. A timestamp before the first one ever
    /// recorded lands in the first bucket.
    pub fn record(&mut self, ts_ns: u64, value: u64) {
        let i = self.bucket_for(ts_ns);
        self.buckets[i] = self.combine(self.buckets[i], value);
    }

    /// Adds to each bucket the nanoseconds of `[start_ns, end_ns)` it
    /// covers. For `Merge::Sum` series.
    pub fn add_span(&mut self, start_ns: u64, end_ns: u64) {
        if end_ns <= start_ns {
            return;
        }
        // Make room for both ends first: growing can coarsen the series,
        // which changes every index.
        self.bucket_for(start_ns);
        let last = self.bucket_for(end_ns - 1);
        let origin = self.origin_ns.unwrap_or(0);
        let first = self.index_of(start_ns);
        for i in first..=last {
            let lo = origin.saturating_add(i as u64 * self.bucket_ns);
            let hi = lo.saturating_add(self.bucket_ns);
            // The first and last buckets also take whatever falls outside
            // the series (before its origin, or past a saturated end), so
            // no time is lost.
            let from = if i == first { start_ns } else { lo };
            let to = if i == last { end_ns } else { hi };
            let covered = to.saturating_sub(from);
            self.buckets[i] = self.buckets[i].saturating_add(covered);
        }
    }

    /// Spreads `amount` over `[start_ns, end_ns)` in proportion to the time
    /// each bucket covers, losing nothing to rounding. For a `Sum` series
    /// fed by a counter read at intervals: what was counted happened during
    /// the interval, not at the instant it was read.
    pub fn add_amount(&mut self, start_ns: u64, end_ns: u64, amount: u64) {
        if end_ns <= start_ns {
            let i = self.bucket_for(start_ns);
            self.buckets[i] = self.buckets[i].saturating_add(amount);
            return;
        }
        self.bucket_for(start_ns);
        let last = self.bucket_for(end_ns - 1);
        let origin = self.origin_ns.unwrap_or(0);
        let first = self.index_of(start_ns);
        let span = u128::from(end_ns - start_ns);
        let mut given = 0u64;
        for i in first..=last {
            let lo = origin.saturating_add(i as u64 * self.bucket_ns);
            let hi = lo.saturating_add(self.bucket_ns);
            let covered = hi.min(end_ns).saturating_sub(lo.max(start_ns));
            let share = if i == last {
                amount - given
            } else {
                (u128::from(amount) * u128::from(covered) / span) as u64
            };
            given += share;
            self.buckets[i] = self.buckets[i].saturating_add(share);
        }
    }

    /// `columns` values covering `[from_ns, to_ns)`. A `Max` column is the
    /// peak of the buckets it touches; a `Sum` column is the share of each
    /// bucket it covers.
    pub fn resample(&self, from_ns: u64, to_ns: u64, columns: usize) -> Vec<u64> {
        let mut out = vec![0u64; columns];
        let Some(origin) = self.origin_ns else {
            return out;
        };
        if to_ns <= from_ns || columns == 0 {
            return out;
        }
        let range = u128::from(to_ns - from_ns);
        let width = u128::from(self.bucket_ns);
        let end = u128::from(origin) + width * self.buckets.len() as u128;
        for (c, slot) in out.iter_mut().enumerate() {
            let lo = u128::from(from_ns) + range * c as u128 / columns as u128;
            let hi = u128::from(from_ns) + range * (c as u128 + 1) / columns as u128;
            let (lo, hi) = (lo.max(u128::from(origin)), hi.min(end));
            if hi <= lo {
                continue;
            }
            let first = ((lo - u128::from(origin)) / width) as usize;
            let last = ((hi - 1 - u128::from(origin)) / width) as usize;
            let mut acc = 0u128;
            for i in first..=last.min(self.buckets.len() - 1) {
                let value = u128::from(self.buckets[i]);
                match self.merge {
                    Merge::Max => acc = acc.max(value),
                    Merge::Sum => {
                        let b_lo = u128::from(origin) + width * i as u128;
                        let covered = hi.min(b_lo + width) - lo.max(b_lo);
                        acc += value * covered / width;
                    }
                }
            }
            *slot = u64::try_from(acc).unwrap_or(u64::MAX);
        }
        out
    }

    fn combine(&self, a: u64, b: u64) -> u64 {
        match self.merge {
            Merge::Max => a.max(b),
            Merge::Sum => a.saturating_add(b),
        }
    }

    /// The bucket `ts_ns` falls in with the series as it is, clamped to its
    /// ends.
    fn index_of(&self, ts_ns: u64) -> usize {
        let origin = self.origin_ns.unwrap_or(0);
        let i = ts_ns.saturating_sub(origin) / self.bucket_ns;
        usize::try_from(i)
            .unwrap_or(usize::MAX)
            .min(self.buckets.len().saturating_sub(1))
    }

    /// The bucket for `ts_ns`, growing the series up to it and coarsening
    /// it as often as needed to stay within `SERIES_MAX_BUCKETS`.
    fn bucket_for(&mut self, ts_ns: u64) -> usize {
        let origin = *self.origin_ns.get_or_insert(ts_ns - ts_ns % self.bucket_ns);
        let mut i = ts_ns.saturating_sub(origin) / self.bucket_ns;
        while i >= SERIES_MAX_BUCKETS as u64 && self.coarsen() {
            let origin = self.origin_ns.unwrap_or(0);
            i = ts_ns.saturating_sub(origin) / self.bucket_ns;
        }
        let i = (i.min(SERIES_MAX_BUCKETS as u64 - 1)) as usize;
        if i >= self.buckets.len() {
            self.buckets.resize(i + 1, 0);
        }
        i
    }

    /// Halves the resolution. Returns false when the bucket width cannot
    /// double any more.
    fn coarsen(&mut self) -> bool {
        let Some(doubled) = self.bucket_ns.checked_mul(2) else {
            return false;
        };
        // Pairs must start on a multiple of the new width, or every later
        // coarsening would pair buckets differently.
        if let Some(origin) = self.origin_ns {
            if origin % doubled != 0 {
                self.origin_ns = Some(origin - self.bucket_ns);
                self.buckets.insert(0, 0);
            }
        }
        let merged = self
            .buckets
            .chunks(2)
            .map(|pair| self.combine(pair[0], pair.get(1).copied().unwrap_or(0)))
            .collect();
        self.buckets = merged;
        self.bucket_ns = doubled;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{SERIES_BUCKET_NS, SERIES_MAX_BUCKETS};

    const B: u64 = SERIES_BUCKET_NS;

    #[test]
    fn max_series_keeps_the_peak_of_each_bucket() {
        let mut s = Series::new(Merge::Max);
        s.record(0, 5);
        s.record(B - 1, 9);
        s.record(B, 3);
        assert_eq!(s.resample(0, 2 * B, 2), vec![9, 3]);
    }

    #[test]
    fn sum_series_adds_within_a_bucket() {
        let mut s = Series::new(Merge::Sum);
        s.record(0, 5);
        s.record(B - 1, 9);
        assert_eq!(s.resample(0, B, 1), vec![14]);
    }

    #[test]
    fn add_span_splits_time_across_buckets() {
        let mut s = Series::new(Merge::Sum);
        s.add_span(B / 2, B * 2);
        assert_eq!(s.resample(0, 2 * B, 2), vec![B / 2, B]);
    }

    #[test]
    fn a_span_starting_before_the_origin_loses_no_time() {
        let mut s = Series::new(Merge::Sum);
        s.record(10 * B, 0);
        s.add_span(8 * B, 11 * B + B / 2); // out of order: starts 2 buckets early
        assert_eq!(s.resample(10 * B, 12 * B, 2), vec![3 * B, B / 2]);
    }

    #[test]
    fn an_empty_or_reversed_span_adds_nothing() {
        let mut s = Series::new(Merge::Sum);
        s.add_span(B, B);
        s.add_span(2 * B, B);
        assert!(s.is_empty());
    }

    #[test]
    fn a_full_series_coarsens_instead_of_growing() {
        let mut s = Series::new(Merge::Sum);
        let n = SERIES_MAX_BUCKETS as u64 + 1;
        for i in 0..n {
            s.record(i * B, 1);
        }
        assert!(s.len() <= SERIES_MAX_BUCKETS);
        assert_eq!(s.bucket_ns(), 2 * B);
        // Nothing lost: the whole range, taken to a bucket boundary.
        let total: u64 = s.resample(0, (n + 1) * B, 1).iter().sum();
        assert_eq!(total, n);
    }

    #[test]
    fn coarsening_a_max_series_keeps_the_peaks() {
        let mut s = Series::new(Merge::Max);
        s.record(0, 7);
        s.record(B, 3);
        s.record(SERIES_MAX_BUCKETS as u64 * B, 1); // forces one coarsening
        assert_eq!(s.bucket_ns(), 2 * B);
        assert_eq!(s.resample(0, 2 * B, 1), vec![7]);
    }

    #[test]
    fn coarsening_keeps_the_origin_aligned_to_the_new_width() {
        // An origin on an odd bucket would shift every merged pair by one.
        let mut s = Series::new(Merge::Max);
        s.record(3 * B, 5);
        s.record((3 + SERIES_MAX_BUCKETS as u64) * B, 1);
        assert_eq!(s.origin_ns(), Some(2 * B));
        assert_eq!(s.resample(2 * B, 4 * B, 1), vec![5]);
    }

    #[test]
    fn a_jump_far_into_the_future_stays_bounded() {
        let mut s = Series::new(Merge::Max);
        s.record(0, 1);
        s.record(u64::MAX - 1, 2);
        assert!(s.len() <= SERIES_MAX_BUCKETS);
        assert_eq!(s.resample(0, u64::MAX, 1), vec![2]);
    }

    #[test]
    fn resample_handles_empty_reversed_and_zero_columns() {
        let s = Series::new(Merge::Max);
        assert_eq!(s.resample(0, 10, 3), vec![0, 0, 0]);
        assert_eq!(s.resample(10, 0, 3), vec![0, 0, 0]);
        assert!(s.resample(0, 10, 0).is_empty());
        assert_eq!(s.origin_ns(), None);
    }

    #[test]
    fn resample_outside_the_recorded_range_is_zero() {
        let mut s = Series::new(Merge::Max);
        s.record(10 * B, 4);
        assert_eq!(s.resample(0, 10 * B, 2), vec![0, 0]);
        assert_eq!(s.resample(11 * B, 20 * B, 2), vec![0, 0]);
        assert_eq!(s.resample(9 * B, 12 * B, 3), vec![0, 4, 0]);
    }

    #[test]
    fn a_sample_before_the_origin_is_clamped_to_the_first_bucket() {
        let mut s = Series::new(Merge::Max);
        s.record(10 * B, 1);
        s.record(0, 7); // out of order
        assert_eq!(s.resample(10 * B, 11 * B, 1), vec![7]);
    }

    #[test]
    fn more_columns_than_buckets_repeats_max_and_spreads_sum() {
        let mut max = Series::new(Merge::Max);
        max.record(0, 8);
        assert_eq!(max.resample(0, B, 4), vec![8, 8, 8, 8]);
        let mut sum = Series::new(Merge::Sum);
        sum.record(0, 8);
        assert_eq!(sum.resample(0, B, 4), vec![2, 2, 2, 2]);
    }

    #[test]
    fn add_amount_spreads_over_the_span_and_conserves_the_total() {
        let mut s = Series::new(Merge::Sum);
        // 1001 units over 3 buckets and a half: nothing may be lost to
        // rounding, or a disk lane would under-report what was read.
        s.add_amount(0, 3 * SERIES_BUCKET_NS + SERIES_BUCKET_NS / 2, 1001);
        let out = s.resample(0, 4 * SERIES_BUCKET_NS, 4);
        assert_eq!(out.iter().sum::<u64>(), 1001);
        assert_eq!(out[0], 286);
        assert_eq!(out[1], 286);
        assert_eq!(out[2], 286);
        assert_eq!(out[3], 143);
    }

    #[test]
    fn add_amount_gives_the_rounding_remainder_to_the_last_bucket() {
        let mut s = Series::new(Merge::Sum);
        s.add_amount(0, 3 * SERIES_BUCKET_NS, 1000);
        assert_eq!(s.resample(0, 3 * SERIES_BUCKET_NS, 3), vec![333, 333, 334]);
    }

    #[test]
    fn add_amount_over_an_empty_span_lands_on_its_instant() {
        let mut s = Series::new(Merge::Sum);
        s.add_amount(SERIES_BUCKET_NS, SERIES_BUCKET_NS, 7);
        assert_eq!(s.resample(0, 2 * SERIES_BUCKET_NS, 2), vec![0, 7]);
    }
}
