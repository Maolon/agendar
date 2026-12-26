use std::collections::BTreeMap;

use crate::model::event::WorkStatus;
use crate::model::ids::{EtaRange, EventId, Harness, NodePath, UtcTime};
use crate::model::state::Calibration;
use crate::reduce::eta;
use crate::reduce::plan::FeatureFold;

pub const MIN_FINISHED_FEATURES: usize = 5;

pub const MIN_HARNESS_SAMPLES: usize = 5;

pub const MAX_SAMPLES: usize = 100;

pub const MIN_SAMPLE_MS: u64 = 60_000;

pub const MIN_RATIO_MILLI: u32 = 100;

pub const MAX_RATIO_MILLI: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub feature: NodePath,
    pub attempt: EventId,
    pub harness: Harness,
    pub completion_order: usize,
    pub estimate_mid_ms: u64,
    pub actual_ms: u64,
    pub ratio_milli: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub finished_features: usize,
    pub samples: Vec<Sample>,
    pub calibration: Vec<Calibration>,
}

impl Report {
    pub fn eligible(&self) -> bool {
        self.finished_features >= MIN_FINISHED_FEATURES
    }

    pub fn ratio_for(&self, harness: Harness) -> Option<u32> {
        self.calibration
            .iter()
            .find(|entry| entry.harness == harness)
            .map(|entry| entry.ratio_milli)
    }
}

fn div_half_up(numerator: u64, denominator: u64) -> u64 {
    if denominator == 0 {
        return 0;
    }
    (numerator + denominator / 2) / denominator
}

pub fn estimate_mid_ms(range: EtaRange) -> u64 {
    let total = u64::from(range.min_s.get()) + u64::from(range.max_s.get());
    total * 1000 / 2
}

pub fn sample_ratio_milli(actual_ms: u64, estimate_mid_ms: u64) -> Option<u64> {
    if estimate_mid_ms == 0 {
        return None;
    }
    Some(div_half_up(actual_ms.saturating_mul(1000), estimate_mid_ms))
}

pub fn median_milli(ratios: &[u64]) -> Option<u64> {
    if ratios.is_empty() {
        return None;
    }
    let mut sorted = ratios.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    Some(if sorted.len().is_multiple_of(2) {
        div_half_up(sorted[middle - 1].saturating_add(sorted[middle]), 2)
    } else {
        sorted[middle]
    })
}

pub fn clamp_ratio(raw: u64) -> u32 {
    u32::try_from(raw)
        .unwrap_or(u32::MAX)
        .clamp(MIN_RATIO_MILLI, MAX_RATIO_MILLI)
}

pub fn report(
    features: &BTreeMap<NodePath, FeatureFold>,
    waits: &BTreeMap<EventId, Vec<(UtcTime, Option<UtcTime>)>>,
    as_of: UtcTime,
) -> Report {
    let mut finished_features = 0_usize;
    let mut samples: Vec<Sample> = Vec::new();
    for (node, feature) in features {
        if feature.is_watch() {
            continue;
        }
        let mut finished = false;
        for attempt in feature.attempts.values() {
            if attempt.status == WorkStatus::Dropped
                || attempt.reconciled_by.is_some()
                || feature.completed_by_owner(attempt)
            {
                continue;
            }
            let Some((order, completed_at)) = attempt.completion() else {
                continue;
            };
            finished = true;
            let Some(start_eta) = attempt.start_eta else {
                continue;
            };
            let end = completed_at.max(attempt.started_at);
            let pauses = waits.get(&attempt.id).map(Vec::as_slice).unwrap_or(&[]);
            let waited_ms = eta::union_millis(pauses, attempt.started_at, end, as_of);
            let actual_ms = u64::try_from(end.millis() - attempt.started_at.millis())
                .unwrap_or(0)
                .saturating_sub(waited_ms);
            if actual_ms < MIN_SAMPLE_MS {
                continue;
            }
            let estimate_mid = estimate_mid_ms(start_eta);
            let Some(ratio) = sample_ratio_milli(actual_ms, estimate_mid) else {
                continue;
            };
            samples.push(Sample {
                feature: node.clone(),
                attempt: attempt.id.clone(),
                harness: attempt.harness,
                completion_order: order,
                estimate_mid_ms: estimate_mid,
                actual_ms,
                ratio_milli: ratio,
            });
        }
        if finished {
            finished_features += 1;
        }
    }
    samples.sort_by(|left, right| {
        left.completion_order
            .cmp(&right.completion_order)
            .then_with(|| left.attempt.cmp(&right.attempt))
    });

    let mut calibration = Vec::new();
    if finished_features >= MIN_FINISHED_FEATURES {
        let mut per_harness: Vec<(Harness, Vec<u64>)> = Vec::new();
        for sample in &samples {
            match per_harness
                .iter_mut()
                .find(|(harness, _)| *harness == sample.harness)
            {
                Some((_, ratios)) => ratios.push(sample.ratio_milli),
                None => per_harness.push((sample.harness, vec![sample.ratio_milli])),
            }
        }
        for (harness, mut ratios) in per_harness {
            if ratios.len() > MAX_SAMPLES {
                ratios.drain(..ratios.len() - MAX_SAMPLES);
            }
            if ratios.len() < MIN_HARNESS_SAMPLES {
                continue;
            }
            let Some(median) = median_milli(&ratios) else {
                continue;
            };
            calibration.push(Calibration {
                harness,
                samples: u32::try_from(ratios.len()).unwrap_or(u32::MAX),
                ratio_milli: clamp_ratio(median),
            });
        }
    }

    Report {
        finished_features,
        samples,
        calibration,
    }
}
