//! Silence detection for Remove Silences: the passages of a level envelope
//! ([`crate::ducking::envelope_db`]) that stay at or under a threshold for at least a minimum time,
//! and an automatic threshold set from the recording's own noise floor and level.
//!
//! Pure functions on plain slices; times are seconds, levels dBFS.

use crate::ducking;

/// Frames at or under this level are digital silence (an edit, a generated pause), not the
/// recording's noise floor.
pub const DIGITAL_SILENCE_DB: f32 = -100.0;

/// Where [`auto_threshold`] put the threshold, and why.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Threshold {
    /// The recording's noise floor: the 10th percentile of the frames above digital silence
    /// ([`DIGITAL_SILENCE_DB`] when the quiet passages are digital silence).
    pub floor_db: f32,
    /// The level of the sound itself: the 95th percentile of the frames above digital silence.
    pub level_db: f32,
    /// Frames at or under this level are silent.
    pub threshold_db: f32,
}

/// The silence threshold of an envelope: 30 % of the way from its noise floor up to its level, and
/// at least 6 dB above the floor (the rule craft-asr uses to find the pauses between words).
///
/// Two cases have no usable floor among the sounding frames, because the level is within 6 dB of
/// it: when the quiet passages are digital silence, the floor is digital silence itself; when the
/// sound is steady throughout (music, a constant noise), only dips at least 6 dB under its floor
/// count as silent, so a recording without pauses yields none. `None` when the envelope holds no
/// sound at all.
pub fn auto_threshold(env_db: &[f32]) -> Option<Threshold> {
    let mut s: Vec<f32> = env_db.iter().copied().filter(|v| *v > DIGITAL_SILENCE_DB).collect();
    if s.is_empty() {
        return None;
    }
    let has_digital_silence = s.len() < env_db.len();
    s.sort_by(f32::total_cmp);
    let q = |p: f32| s[((s.len() - 1) as f32 * p) as usize];
    let (floor, level) = (q(0.10), q(0.95));
    let threshold = (floor + 0.3 * (level - floor)).max(floor + 6.0);
    if threshold < level {
        return Some(Threshold { floor_db: floor, level_db: level, threshold_db: threshold });
    }
    if has_digital_silence {
        let threshold = DIGITAL_SILENCE_DB + 0.3 * (level - DIGITAL_SILENCE_DB);
        return Some(Threshold { floor_db: DIGITAL_SILENCE_DB, level_db: level, threshold_db: threshold });
    }
    Some(Threshold { floor_db: floor, level_db: level, threshold_db: floor - 6.0 })
}

/// Silent passages `(start_s, end_s)` of an envelope: runs of frames at or under `threshold_db`
/// that last at least `min_silence_s`. A sound shorter than `ignore_s` (a click, a short breath)
/// does not break a silence. Frame `k` covers `[k·hop, (k+1)·hop)`; the passages lie in
/// `[0, len·hop)`, sorted and disjoint.
pub fn find(env_db: &[f32], hop_s: f32, threshold_db: f32, min_silence_s: f32, ignore_s: f32) -> Vec<(f64, f64)> {
    // the f32 hop rounded to whole microseconds, as `ducking::activity` does
    let hop = (hop_s as f64 * 1e6).round() / 1e6;
    let total = env_db.len() as f64 * hop;
    let min = min_silence_s.max(0.0) as f64 - 1e-9;
    // the sound: quiet gaps shorter than a silence are bridged first, then short blips dropped
    let sound = ducking::activity(env_db, hop_s, threshold_db, ignore_s.max(0.0), min_silence_s.max(0.0));
    let mut out = Vec::new();
    let mut t = 0.0f64;
    for (a, b) in sound {
        if a - t >= min && a > t {
            out.push((t, a));
        }
        t = b;
    }
    if total - t >= min && total > t {
        out.push((t, total));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOP: f32 = 0.01;

    /// An envelope of `secs` seconds at `quiet` dBFS with `loud` dBFS over each `(start, end)`.
    fn env(secs: f64, quiet: f32, loud: f32, on: &[(f64, f64)]) -> Vec<f32> {
        (0..(secs / HOP as f64).round() as usize)
            .map(|k| {
                let t = (k as f64 + 0.5) * HOP as f64;
                if on.iter().any(|(a, b)| t >= *a && t < *b) { loud } else { quiet }
            })
            .collect()
    }

    #[test]
    fn threshold_sits_between_noise_floor_and_level() {
        let e = env(10.0, -60.0, -15.0, &[(0.0, 3.0), (5.0, 9.0)]);
        let t = auto_threshold(&e).unwrap();
        assert!(t.floor_db < t.threshold_db && t.threshold_db < t.level_db, "{t:?}");
    }

    #[test]
    fn digital_silence_pauses_still_get_a_threshold_under_the_sound() {
        // the only sounding frames are the loud ones: no recorded floor
        let e = env(10.0, ducking::FLOOR_DB, -20.0, &[(0.0, 3.0), (5.0, 9.0)]);
        let t = auto_threshold(&e).unwrap();
        assert!(t.threshold_db < -20.0 && t.threshold_db > DIGITAL_SILENCE_DB, "{t:?}");
        assert_eq!(find(&e, HOP, t.threshold_db, 0.5, 0.05).len(), 2, "the pause and the end");
    }

    #[test]
    fn steady_sound_has_no_silence() {
        let e: Vec<f32> = (0..1000).map(|k| -20.0 + (k % 7) as f32 * 0.5).collect();
        let t = auto_threshold(&e).unwrap();
        assert!(find(&e, HOP, t.threshold_db, 0.5, 0.05).is_empty(), "{t:?}");
    }

    #[test]
    fn no_sound_has_no_threshold() {
        assert!(auto_threshold(&[ducking::FLOOR_DB; 100]).is_none());
        assert!(auto_threshold(&[]).is_none());
    }

    #[test]
    fn long_quiet_runs_are_silences_short_ones_are_not() {
        // sound, 2 s pause, sound, 0.3 s pause, sound, 1 s tail
        let e = env(7.0, -60.0, -15.0, &[(0.0, 1.0), (3.0, 4.0), (4.3, 6.0)]);
        let s = find(&e, HOP, -40.0, 0.5, 0.05);
        assert_eq!(s.len(), 2, "{s:?}");
        assert!((s[0].0 - 1.0).abs() < 0.02 && (s[0].1 - 3.0).abs() < 0.02, "{s:?}");
        assert!((s[1].0 - 6.0).abs() < 0.02 && (s[1].1 - 7.0).abs() < 1e-9, "the tail runs to the end: {s:?}");
    }

    #[test]
    fn a_click_does_not_break_a_silence() {
        let e = env(5.0, -60.0, -15.0, &[(0.0, 1.0), (2.0, 2.02), (4.0, 5.0)]);
        let s = find(&e, HOP, -40.0, 0.5, 0.05);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(s[0].0 < 2.0 && s[0].1 > 2.02, "{s:?}");
        // a sound longer than `ignore_s` splits it
        assert_eq!(find(&e, HOP, -40.0, 0.5, 0.01).len(), 2);
    }

    #[test]
    fn leading_silence_starts_at_zero() {
        let e = env(3.0, -60.0, -15.0, &[(1.0, 3.0)]);
        let s = find(&e, HOP, -40.0, 0.5, 0.05);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].0, 0.0);
    }
}
