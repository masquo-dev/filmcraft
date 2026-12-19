//! Remove Silences (`silence.*`): find the passages where the sequence's sound stays quiet and cut
//! them out, with no transcript and no model to download (`transcript.removePauses` does the same
//! from the words of a transcript).
//!
//! The sound of the enabled clips on the audible audio tracks (or on `tracks`) is summed as the
//! clips play it (clip effects and gain, before track volume), measured as a level envelope (10 ms
//! hops, 50 ms window, the one Essential Sound ducking listens to) and compared with a threshold:
//! automatic by default, set from the recording's own noise floor and level
//! ([`filmcraft_audio_dsp::silence::auto_threshold`]), or `thresholdDb`. A quiet run of at least
//! `minSeconds` is a silence; a sound shorter than `ignoreSeconds` (a click) does not break one.
//! Each silence keeps `keepSeconds` next to the sound on both sides (none at the sequence's start
//! and end) and is snapped inward to frames.
//!
//! | command | does |
//! |---|---|
//! | `silence.detect` | lists the silences and the threshold used; changes nothing |
//! | `silence.remove` | `mode` `remove` (default): ripple-deletes the silences on every unlocked track, closing the gaps; `split`: adds edits at their edges and removes nothing; `markers`: marks each with a sequence marker. One undo step. |

use serde_json::{Value, json};

use filmcraft_audio_dsp::silence;
use filmcraft_edit::transcript as tx;
use filmcraft_project::{Label, Marker, MarkerId, MarkerKind, Track, TrackId, TrackItem};
use filmcraft_time::{Tick, TimeRange};

use crate::commands::{CommandSpec, bad, has_seq, str_p, track_p};
use crate::essential_sound::{DUCK_HOP_S, trigger_envelope};
use crate::{EngineError, Result, Session};

/// The silences found, and the threshold they were found with.
struct Found {
    ranges: Vec<TimeRange>,
    threshold_db: f32,
    /// The automatic threshold's floor and level; `None` with `thresholdDb`.
    auto: Option<silence::Threshold>,
}

/// A seconds parameter, `default` when absent; an error outside `[0, 3600]`.
fn seconds_p(p: &Value, k: &str, default: f64, cmd: &str) -> Result<f64> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite() && (0.0..=3600.0).contains(x))
            .ok_or_else(|| bad(cmd, format!("`{k}` must be a number of seconds from 0 to 3600"))),
    }
}

/// Whether an audio track is heard: not muted, and soloed when any track is.
fn audible(t: &Track, any_solo: bool) -> bool {
    !t.muted && (!any_solo || t.solo)
}

/// The audio tracks listened to: `tracks` ("A1", or track ids), else every audible audio track.
fn listened(s: &Session, p: &Value, cmd: &str) -> Result<Vec<TrackId>> {
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    match p.get("tracks") {
        None | Some(Value::Null) => {
            let any_solo = seq.audio_tracks.iter().any(|t| t.solo);
            Ok(seq.audio_tracks.iter().filter(|t| audible(t, any_solo)).map(|t| t.id).collect())
        }
        Some(Value::Array(a)) => {
            let mut out = Vec::new();
            for v in a {
                let Some(id) = track_p(s, &json!({ "track": v }), "track", cmd)? else { continue };
                if !seq.audio_tracks.iter().any(|t| t.id == id) {
                    return Err(bad(cmd, format!("`tracks` lists audio tracks only, not {v}")));
                }
                out.push(id);
            }
            Ok(out)
        }
        Some(_) => Err(bad(cmd, "`tracks` must be a list of audio tracks such as [\"A1\"]")),
    }
}

fn find(s: &Session, p: &Value, cmd: &str) -> Result<Found> {
    let min = seconds_p(p, "minSeconds", 0.5, cmd)?;
    let keep = seconds_p(p, "keepSeconds", 0.15, cmd)?;
    let ignore = seconds_p(p, "ignoreSeconds", 0.05, cmd)?;
    if min < DUCK_HOP_S {
        return Err(bad(cmd, format!("`minSeconds` must be at least {DUCK_HOP_S}")));
    }
    let tracks = listened(s, p, cmd)?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let items: Vec<&TrackItem> = seq.audio_tracks.iter().filter(|t| tracks.contains(&t.id)).flat_map(|t| t.items.iter()).filter(|i| i.enabled).collect();
    if items.is_empty() {
        return Err(bad(cmd, "there is no enabled audio clip on the tracks listened to"));
    }
    let sr = seq.settings.sample_rate.max(1);
    let end = seq.duration();
    let provider = s.media.provider(s.project.clone(), s.services.clone());
    let env = trigger_envelope(&items, 0, end.to_units_floor(sr as i64), sr, &provider);
    let (threshold_db, auto) = match p.get("thresholdDb") {
        None | Some(Value::Null) => {
            let t = silence::auto_threshold(&env).ok_or_else(|| bad(cmd, "the audio listened to is silent throughout"))?;
            (t.threshold_db, Some(t))
        }
        Some(v) => {
            let db = v
                .as_f64()
                .filter(|x| x.is_finite() && (-120.0..=0.0).contains(x))
                .ok_or_else(|| bad(cmd, "`thresholdDb` must be a level from -120 to 0 dBFS"))?;
            (db as f32, None)
        }
    };
    let rate = seq.settings.frame_rate;
    let keep = Tick::from_seconds_f64(keep);
    let mut ranges = Vec::new();
    for (a, b) in silence::find(&env, DUCK_HOP_S as f32, threshold_db, min as f32, ignore as f32) {
        let (a, b) = (Tick::from_seconds_f64(a).min(end), Tick::from_seconds_f64(b).min(end));
        // keep some quiet next to the sound, none before the first sound or after the last
        let start = if a <= Tick::ZERO { Tick::ZERO } else { a + keep };
        let stop = if b >= end { end } else { b - keep };
        // inward to frames: never into the sound
        let mut s2 = rate.snap(start);
        if s2 < start {
            s2 += rate.frame_duration();
        }
        let e2 = if stop >= end { end } else { rate.snap(stop) };
        if e2 > s2 {
            ranges.push(TimeRange::from_bounds(s2, e2));
        }
    }
    Ok(Found { ranges, threshold_db, auto })
}

fn report(f: &Found) -> Value {
    let list: Vec<Value> = f
        .ranges
        .iter()
        .map(|r| {
            json!({
                "start": r.start.0,
                "end": r.end().0,
                "startSeconds": r.start.seconds(),
                "endSeconds": r.end().seconds(),
                "seconds": r.duration.seconds(),
            })
        })
        .collect();
    let total: f64 = f.ranges.iter().map(|r| r.duration.seconds()).sum();
    json!({
        "count": f.ranges.len(),
        "seconds": total,
        "silences": list,
        "thresholdDb": f.threshold_db,
        "auto": f.auto.is_some(),
        "floorDb": f.auto.map(|t| t.floor_db),
        "levelDb": f.auto.map(|t| t.level_db),
    })
}

fn detect(s: &mut Session, p: &Value) -> Result<Value> {
    Ok(report(&find(s, p, "silence.detect")?))
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "silence.remove";
    let mode = str_p(p, "mode").unwrap_or("remove");
    if !matches!(mode, "remove" | "split" | "markers") {
        return Err(bad(cmd, "`mode` must be remove, split or markers"));
    }
    let found = find(s, p, cmd)?;
    let mut out = report(&found);
    out["mode"] = json!(mode);
    if found.ranges.is_empty() {
        return Ok(out);
    }
    let ranges = found.ranges;
    match mode {
        "remove" => {
            let removed = s.edit_sequence("Remove Silences", |q, ctx, _| Ok(tx::ripple_delete_ranges(q, ranges, ctx)))?;
            out["removedSeconds"] = json!(removed.seconds());
        }
        "split" => s.edit_sequence("Split at Silences", |q, ctx, _| {
            let tracks: Vec<TrackId> = q.all_tracks().filter(|t| !t.locked).map(|t| t.id).collect();
            for r in &ranges {
                for t in [r.start, r.end()] {
                    filmcraft_edit::razor(q, &tracks, t, ctx);
                }
            }
            Ok(())
        })?,
        _ => s.edit_sequence("Mark Silences", |q, ctx, _| {
            for r in &ranges {
                q.markers.push(Marker {
                    url: String::new(),
                    author: String::new(),
                    custom_color: None,
                    id: MarkerId(ctx.alloc()),
                    start: r.start,
                    duration: r.duration,
                    name: "Silence".into(),
                    comment: String::new(),
                    kind: MarkerKind::Comment,
                    color: Label::Rose,
                });
            }
            q.markers.sort_by_key(|m| m.start);
            Ok(())
        })?,
    }
    Ok(out)
}

fn spec(
    id: &'static str,
    label: &'static str,
    menu: &'static [&'static str],
    params: &'static str,
    run: fn(&mut Session, &Value) -> Result<Value>,
    journal: bool,
) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled: has_seq, run, journal, named: crate::commands::NamedKeys::NONE }
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec(
            "silence.detect",
            "Find Silences",
            &[],
            r#"{"thresholdDb":f? (default automatic),"minSeconds":f? (0.5),"keepSeconds":f? (0.15),"ignoreSeconds":f? (0.05),"tracks":["A1"|id]? (default the audible audio tracks)}"#,
            detect,
            false,
        ),
        spec(
            "silence.remove",
            "Remove Silences",
            &["Sequence"],
            r#"{"mode":"remove|split|markers"? (remove),"thresholdDb":f? (default automatic),"minSeconds":f? (0.5),"keepSeconds":f? (0.15),"ignoreSeconds":f? (0.05),"tracks":["A1"|id]? (default the audible audio tracks)}"#,
            remove,
            true,
        ),
    ]
}
