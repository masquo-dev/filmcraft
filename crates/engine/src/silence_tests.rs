//! Remove Silences: detection on the clips' sound, the three modes, undo, steady sound, options.

use std::sync::Arc;

use filmcraft_project::ClipId;
use filmcraft_time::Tick;
use serde_json::json;

use super::*;

const SR: u32 = 48_000;

/// Sound over 0–1 s, a 2 s pause, sound over 3–4 s, a 0.3 s pause (too short to cut), sound over
/// 4.3–5 s, then 3 s of quiet to the end.
const ON: &[(f64, f64)] = &[(0.0, 1.0), (3.0, 4.0), (4.3, 5.0)];

/// `secs` of a 220 Hz tone at amplitude 0.3 (≈ −13.5 dBFS) over each `(start, end)` of `on`, on a
/// deterministic noise floor of about −65 dBFS everywhere, as a recorded voice track has.
fn bursts(secs: f64, on: &[(f64, f64)]) -> Vec<f32> {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    (0..(secs * SR as f64) as usize)
        .map(|i| {
            let t = i as f64 / SR as f64;
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let noise = (((seed >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0) * 0.001;
            let tone = if on.iter().any(|(a, b)| t >= *a && t < *b) { 0.3 * (2.0 * std::f64::consts::PI * 220.0 * t).sin() as f32 } else { 0.0 };
            tone + noise
        })
        .collect()
}

/// A session with one sequence and `x` (mono, played on both sides) on A1 at 0 s.
fn session_with(x: &[f32]) -> (Session, ClipId) {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "silence", "audio": 2, "video": 1})).unwrap();
    let inter: Vec<f32> = x.iter().flat_map(|v| [*v, *v]).collect();
    let bytes: Arc<[u8]> = crate::previews::write_wav_f32(&inter, SR).into();
    let item = crate::commands::import_bytes(&mut s, "/voice.wav", bytes, None).unwrap();
    let r = s.execute("timeline.place", json!({"item": item.0, "audioTrack": "A1", "seconds": 0.0})).unwrap();
    s.execute("edit.deselectAll", json!({})).unwrap();
    (s, ClipId(r["clips"][0].as_u64().unwrap()))
}

fn duration(s: &Session) -> f64 {
    s.active_sequence().unwrap().duration().seconds()
}

fn a1(s: &Session) -> Vec<filmcraft_project::TrackItem> {
    s.active_sequence().unwrap().audio_tracks[0].items.clone()
}

fn secs(v: &serde_json::Value) -> f64 {
    v.as_f64().unwrap()
}

#[test]
fn detect_finds_the_long_pauses_and_changes_nothing() {
    let (mut s, _) = session_with(&bursts(8.0, ON));
    let end = duration(&s);
    let r = s.execute("silence.detect", json!({})).unwrap();
    let list = r["silences"].as_array().unwrap();
    assert_eq!(list.len(), 2, "the 2 s pause and the tail, not the 0.3 s pause: {r}");
    let (a, b) = (secs(&list[0]["startSeconds"]), secs(&list[0]["endSeconds"]));
    assert!(a > 1.0 && b < 3.0 && b - a > 1.5, "the pause keeps some quiet next to the sound: {r}");
    assert!(secs(&list[1]["startSeconds"]) > 5.0, "{r}");
    assert!((secs(&list[1]["endSeconds"]) - end).abs() < 1e-6, "the tail runs to the end: {r}");
    assert!(r["auto"].as_bool().unwrap());
    assert!(secs(&r["floorDb"]) < secs(&r["thresholdDb"]) && secs(&r["thresholdDb"]) < secs(&r["levelDb"]), "{r}");
    assert!((duration(&s) - end).abs() < 1e-9, "detect changes nothing");
    assert_eq!(a1(&s).len(), 1);
    // a fixed threshold between the noise and the sound finds the same pauses
    let fixed = s.execute("silence.detect", json!({"thresholdDb": -40.0})).unwrap();
    assert_eq!(fixed["count"], 2, "{fixed}");
    assert!(!fixed["auto"].as_bool().unwrap());
    // a longer minimum leaves only the tail
    assert_eq!(s.execute("silence.detect", json!({"minSeconds": 2.5})).unwrap()["count"], 1);
}

#[test]
fn remove_closes_the_gaps_in_one_undo_step() {
    let (mut s, _) = session_with(&bursts(8.0, ON));
    let end = duration(&s);
    let r = s.execute("silence.remove", json!({})).unwrap();
    let removed = secs(&r["removedSeconds"]);
    assert!(removed > 4.0 && removed < 5.0, "about 1.7 s of the pause and 2.85 s of the tail: {r}");
    assert!((duration(&s) - (end - removed)).abs() < 1e-6, "{} after removing {removed} of {end}", duration(&s));
    let clips = a1(&s);
    assert_eq!(clips.len(), 2, "the two sounding parts, the short pause kept inside the second");
    assert_eq!(clips[1].start, clips[0].end(), "no gap left");
    let src = clips[1].source_in.seconds();
    assert!(src > 2.7 && src < 3.0, "the second part starts just before its sound: {src}");
    s.execute("edit.undo", json!({})).unwrap();
    assert!((duration(&s) - end).abs() < 1e-9, "undo restores the length");
    assert_eq!(a1(&s).len(), 1);
}

#[test]
fn split_and_markers_remove_nothing() {
    let (mut s, _) = session_with(&bursts(8.0, ON));
    let end = duration(&s);
    s.execute("silence.remove", json!({"mode": "split"})).unwrap();
    assert!((duration(&s) - end).abs() < 1e-9, "split removes nothing");
    assert_eq!(a1(&s).len(), 4, "edits at both edges of the pause and at the start of the tail");
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("silence.remove", json!({"mode": "markers"})).unwrap();
    let seq = s.active_sequence().unwrap();
    assert_eq!(seq.markers.len(), 2);
    assert!(seq.markers.iter().all(|m| m.duration > Tick::ZERO));
    assert_eq!(a1(&s).len(), 1);
    assert!((duration(&s) - end).abs() < 1e-9, "markers remove nothing");
}

#[test]
fn steady_sound_has_no_silence() {
    let (mut s, _) = session_with(&bursts(3.0, &[(0.0, 3.0)]));
    let end = duration(&s);
    let r = s.execute("silence.remove", json!({})).unwrap();
    assert_eq!(r["count"], 0, "{r}");
    assert!((duration(&s) - end).abs() < 1e-9, "nothing removed");
}

#[test]
fn bad_options_and_nothing_to_listen_to_are_errors() {
    let (mut s, _) = session_with(&bursts(3.0, ON));
    assert!(s.execute("silence.detect", json!({"minSeconds": -1})).is_err());
    assert!(s.execute("silence.detect", json!({"thresholdDb": 10})).is_err());
    assert!(s.execute("silence.remove", json!({"mode": "delete"})).is_err());
    assert!(s.execute("silence.detect", json!({"tracks": ["V1"]})).is_err(), "only audio tracks are listened to");
    assert!(s.execute("silence.detect", json!({"tracks": ["A2"]})).is_err(), "A2 is empty");
    assert!(s.execute("silence.detect", json!({"tracks": ["A1"]})).is_ok());
    let mut empty = Session::default();
    empty.execute("file.newSequence", json!({"name": "empty", "audio": 1, "video": 1})).unwrap();
    assert!(empty.execute("silence.detect", json!({})).is_err());
}
