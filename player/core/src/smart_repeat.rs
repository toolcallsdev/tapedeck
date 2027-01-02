//! Smart Repeat ("Infinite Jukebox") plan models and deterministic beat-jump scheduler
//! (inspired by Aurral's `lib/smartRepeat.ts` and `InfiniteBeats`).

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Starting branch probability at each beat with outgoing jumps (Aurral's `minRandomBranchChance`).
pub const SMART_REPEAT_MIN_CHANCE: f64 = 0.18;
/// Maximum branch probability reached as playback passes branch points without jumping.
pub const SMART_REPEAT_MAX_CHANCE: f64 = 0.50;
/// Probability ramp added at each visited branch point until a jump fires.
pub const SMART_REPEAT_CHANCE_DELTA: f64 = 0.018;
/// Lead/lag tolerance (in seconds) around an exit beat so periodic ticks never miss a branch point.
const EXIT_TOLERANCE_S: f64 = 0.08;
/// Default deterministic PRNG seed when the caller does not supply one.
const DEFAULT_SEED: u64 = 0x9e37_79b9_7f4a_7c15;

/// A single beat-aligned jump from `exit` seconds to `enter` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SmartRepeatJump {
    pub enter: f64,
    pub exit: f64,
    /// Similarity distance (lower = smoother transition). Also accepts Aurral's `score`.
    #[serde(alias = "score")]
    pub distance: f64,
}

/// Server-computed beat grid and jump candidates for Smart Repeat (`GET /api/track/{id}/smart-repeat`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SmartRepeatPlan {
    pub available: bool,
    pub bpm: Option<f64>,
    pub beats: Vec<f64>,
    #[serde(alias = "lastBranch")]
    pub last_branch: Option<f64>,
    pub jumps: Vec<SmartRepeatJump>,
}

#[derive(Debug, Clone)]
struct ExitGroup {
    exit: f64,
    /// Round-robin queue of jump destinations so repeated visits explore different branches.
    destinations: VecDeque<SmartRepeatJump>,
}

/// Deterministic beat-jump scheduler for Smart Repeat.
///
/// Tracks playback position across periodic polls, ramps branch probability on each passed
/// exit beat, rotates through destinations at each exit point for variety, and forces a jump
/// at `last_branch` so the song loops indefinitely while Smart Repeat is enabled.
#[derive(Debug, Clone)]
pub struct SmartRepeatScheduler {
    plan: SmartRepeatPlan,
    groups: Vec<ExitGroup>,
    last_branch: Option<f64>,
    chance: f64,
    rng: u64,
    last_position: Option<f64>,
    last_exit_considered: Option<usize>,
    jump_count: u64,
    last_jump: Option<SmartRepeatJump>,
}

impl SmartRepeatScheduler {
    pub fn new(plan: SmartRepeatPlan) -> Self {
        Self::with_seed(plan, DEFAULT_SEED)
    }

    pub fn with_seed(plan: SmartRepeatPlan, seed: u64) -> Self {
        let mut sorted: Vec<SmartRepeatJump> = plan
            .jumps
            .iter()
            .copied()
            .filter(|j| j.enter.is_finite() && j.exit.is_finite() && j.enter >= 0.0 && j.exit > 0.0)
            .collect();
        sorted.sort_by(|a, b| {
            a.exit
                .total_cmp(&b.exit)
                .then_with(|| a.distance.total_cmp(&b.distance))
                .then_with(|| a.enter.total_cmp(&b.enter))
        });

        let mut groups: Vec<ExitGroup> = Vec::new();
        for jump in sorted {
            if let Some(last) = groups.last_mut().filter(|g| (g.exit - jump.exit).abs() < 1e-4) {
                last.destinations.push_back(jump);
            } else {
                let mut destinations = VecDeque::new();
                destinations.push_back(jump);
                groups.push(ExitGroup { exit: jump.exit, destinations });
            }
        }

        let last_branch = plan
            .last_branch
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| groups.last().map(|g| g.exit));

        Self {
            plan,
            groups,
            last_branch,
            chance: SMART_REPEAT_MIN_CHANCE,
            rng: if seed == 0 { DEFAULT_SEED } else { seed },
            last_position: None,
            last_exit_considered: None,
            jump_count: 0,
            last_jump: None,
        }
    }

    /// True when the plan is marked available and has at least one valid jump.
    pub fn is_ready(&self) -> bool {
        self.plan.available && !self.groups.is_empty()
    }

    pub fn plan(&self) -> &SmartRepeatPlan {
        &self.plan
    }

    pub fn jump_count(&self) -> u64 {
        self.jump_count
    }

    pub fn last_jump(&self) -> Option<SmartRepeatJump> {
        self.last_jump
    }

    pub fn last_branch(&self) -> Option<f64> {
        self.last_branch
    }

    /// Reset position tracking after a manual user seek so jumps are not spuriously fired across the seek span.
    pub fn notify_seek(&mut self, position: f64) {
        if position.is_finite() && position >= 0.0 {
            self.last_position = Some(position);
            self.last_exit_considered = None;
        }
    }

    /// Poll at the current playback `position` (seconds).
    /// Returns `Some(enter_seconds)` when the player should seek to `enter_seconds`.
    pub fn poll(&mut self, position: f64) -> Option<f64> {
        if !self.is_ready() || !position.is_finite() || position < 0.0 {
            return None;
        }
        let prev = match self.last_position {
            Some(p) => p,
            None => {
                // Even if enabled near the end of the track, never let playback run past `last_branch`.
                if let Some(lb) = self.last_branch
                    && position >= lb - EXIT_TOLERANCE_S
                    && let Some(idx) = self.last_branch_group_index(lb)
                {
                    return self.execute_jump(idx);
                }
                self.last_position = Some(position);
                return None;
            }
        };

        // If playback moved backward externally (e.g. seek without notify), resync cleanly.
        if position + 0.5 < prev {
            self.last_position = Some(position);
            self.last_exit_considered = None;
            return None;
        }

        // Force jump if we reached or crossed `last_branch` so the song never ends.
        if let Some(lb) = self.last_branch
            && position >= lb - EXIT_TOLERANCE_S
            && let Some(idx) = self.last_branch_group_index(lb)
        {
            self.chance = SMART_REPEAT_MIN_CHANCE;
            return self.execute_jump(idx);
        }

        // Find the earliest exit group crossed in `(prev - tol, position + tol]` not yet rolled.
        let candidate = self.groups.iter().enumerate().find_map(|(i, g)| {
            if Some(i) == self.last_exit_considered {
                return None;
            }
            let crossed = prev <= g.exit + EXIT_TOLERANCE_S && position >= g.exit - EXIT_TOLERANCE_S;
            crossed.then_some(i)
        });

        self.last_position = Some(position);

        let idx = candidate?;
        self.last_exit_considered = Some(idx);

        if self.should_branch(self.groups[idx].exit) {
            return self.execute_jump(idx);
        }
        None
    }

    fn last_branch_group_index(&self, lb: f64) -> Option<usize> {
        // Exact match on `last_branch` first, else the latest exit group at or before `lb` (or last group).
        self.groups
            .iter()
            .enumerate()
            .find(|(_, g)| (g.exit - lb).abs() <= EXIT_TOLERANCE_S)
            .map(|(i, _)| i)
            .or_else(|| self.groups.iter().rposition(|g| g.exit <= lb + EXIT_TOLERANCE_S))
            .or_else(|| (!self.groups.is_empty()).then_some(self.groups.len() - 1))
    }

    fn should_branch(&mut self, exit: f64) -> bool {
        if self.last_branch.is_some_and(|lb| (exit - lb).abs() <= EXIT_TOLERANCE_S) {
            self.chance = SMART_REPEAT_MIN_CHANCE;
            return true;
        }
        self.chance = (self.chance + SMART_REPEAT_CHANCE_DELTA).min(SMART_REPEAT_MAX_CHANCE);
        let roll = self.next_unit_f64();
        if roll < self.chance {
            self.chance = SMART_REPEAT_MIN_CHANCE;
            true
        } else {
            false
        }
    }

    fn execute_jump(&mut self, idx: usize) -> Option<f64> {
        let group = self.groups.get_mut(idx)?;
        let jump = group.destinations.pop_front()?;
        // Rotate destination to the back for variety on future passes.
        group.destinations.push_back(jump);
        self.last_position = Some(jump.enter);
        self.last_exit_considered = None;
        self.jump_count += 1;
        self.last_jump = Some(jump);
        Some(jump.enter)
    }

    /// Deterministic xorshift64* returning `[0.0, 1.0)`.
    fn next_unit_f64(&mut self) -> f64 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let bits = x.wrapping_mul(0x2545_f491_4f6c_dd1d);
        ((bits >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plan() -> SmartRepeatPlan {
        SmartRepeatPlan {
            available: true,
            bpm: Some(120.0),
            beats: vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
            last_branch: Some(60.0),
            jumps: vec![
                SmartRepeatJump { exit: 30.0, enter: 10.0, distance: 0.12 },
                SmartRepeatJump { exit: 30.0, enter: 20.0, distance: 0.25 },
                SmartRepeatJump { exit: 60.0, enter: 10.0, distance: 0.15 },
                SmartRepeatJump { exit: 60.0, enter: 20.0, distance: 0.22 },
            ],
        }
    }

    #[test]
    fn inactive_when_unavailable_or_empty() {
        let mut s = SmartRepeatScheduler::new(SmartRepeatPlan { available: false, ..sample_plan() });
        assert!(!s.is_ready());
        assert_eq!(s.poll(30.0), None);
        assert_eq!(s.poll(60.0), None);

        let mut empty = SmartRepeatScheduler::new(SmartRepeatPlan { available: true, jumps: vec![], ..Default::default() });
        assert!(!empty.is_ready());
        assert_eq!(empty.poll(10.0), None);
    }

    #[test]
    fn forces_jump_at_last_branch_and_rotates_destinations() {
        let plan = SmartRepeatPlan {
            available: true,
            bpm: Some(120.0),
            beats: vec![10.0, 20.0, 60.0],
            last_branch: Some(60.0),
            jumps: vec![
                SmartRepeatJump { exit: 60.0, enter: 10.0, distance: 0.1 },
                SmartRepeatJump { exit: 60.0, enter: 20.0, distance: 0.2 },
            ],
        };
        let mut s = SmartRepeatScheduler::with_seed(plan, 42);
        assert_eq!(s.poll(55.0), None);
        // Crossing last_branch must ALWAYS jump, picking best distance (10.0) first.
        assert_eq!(s.poll(60.0), Some(10.0));
        assert_eq!(s.jump_count(), 1);
        // Next time reaching last_branch, destination rotates to 20.0 for variety!
        assert_eq!(s.poll(59.0), None);
        assert_eq!(s.poll(60.0), Some(20.0));
        assert_eq!(s.jump_count(), 2);
        // Third pass rotates back to 10.0.
        assert_eq!(s.poll(59.5), None);
        assert_eq!(s.poll(60.05), Some(10.0));
        assert_eq!(s.jump_count(), 3);
    }

    #[test]
    fn deterministic_for_same_seed_and_never_runs_past_last_branch() {
        let run = |seed: u64| {
            let mut s = SmartRepeatScheduler::with_seed(sample_plan(), seed);
            let mut pos = 0.0;
            let mut jumps = Vec::new();
            for _ in 0..800 {
                pos += 0.25;
                if let Some(enter) = s.poll(pos) {
                    jumps.push((pos, enter));
                    pos = enter;
                }
                assert!(pos <= 60.25, "playback escaped past last_branch at {pos}");
            }
            jumps
        };
        let a = run(12345);
        let b = run(12345);
        assert_eq!(a, b, "same seed must yield identical jump sequence");
        assert!(a.len() >= 2, "must loop repeatedly across 100s of playback");
        let unique_enters: std::collections::HashSet<u64> = a.iter().map(|(_, e)| e.to_bits()).collect();
        assert!(unique_enters.len() >= 2, "variety rotation should visit multiple enter points: {a:?}");
    }

    #[test]
    fn notify_seek_prevents_spurious_jump_across_seek_span() {
        let mut s = SmartRepeatScheduler::with_seed(sample_plan(), 1);
        assert_eq!(s.poll(5.0), None);
        s.notify_seek(45.0);
        // Advancing from 45 -> 46 must NOT think we crossed exit=30.0.
        assert_eq!(s.poll(46.0), None);
        assert_eq!(s.jump_count(), 0);
    }

    #[test]
    fn deserializes_both_tapedeck_and_aurral_field_names() {
        let raw = r#"{"available":true,"bpm":128.5,"beats":[0.5,1.0],"lastBranch":142.0,"jumps":[{"enter":12.0,"exit":142.0,"score":0.08}]}"#;
        let plan: SmartRepeatPlan = serde_json::from_str(raw).unwrap();
        assert!(plan.available);
        assert_eq!(plan.bpm, Some(128.5));
        assert_eq!(plan.last_branch, Some(142.0));
        assert_eq!(plan.jumps.len(), 1);
        assert_eq!(plan.jumps[0].distance, 0.08);
    }
}
