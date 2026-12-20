//! Auto Reframe Sequence: a reframed copy in another aspect, the source untouched, options, undo.

use filmcraft_project::{ItemId, ItemKind, ParamValue, Sequence, TrackItem};
use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn seq(s: &Session, id: ItemId) -> Sequence {
    s.project.sequence(id).unwrap().clone()
}

fn is_picture(s: &Session, it: &TrackItem) -> bool {
    s.project.item(it.item).is_some_and(|pi| matches!(pi.kind, ItemKind::Media(_) | ItemKind::Sequence(_) | ItemKind::Subclip { .. }))
}

fn choice(it: &TrackItem, k: &str) -> Option<u32> {
    let e = it.effects.iter().find(|e| e.effect == "auto_reframe")?;
    match e.params.get(k)?.value {
        ParamValue::Choice(c) => Some(c),
        _ => None,
    }
}

#[test]
fn makes_a_vertical_copy_with_every_picture_clip_reframed() {
    let mut s = demo();
    let src = s.state.active_sequence.unwrap();
    let before = seq(&s, src);
    assert!(before.settings.width > before.settings.height, "the demo is a landscape sequence");
    let r = s.execute("sequence.autoReframe", json!({})).unwrap();
    let id = ItemId(r["sequence"].as_u64().unwrap());
    assert_ne!(id, src);
    assert_eq!(s.state.active_sequence, Some(id), "the copy opens");
    let q = seq(&s, id);
    assert!(q.settings.height > q.settings.width, "vertical: {r}");
    assert_eq!(q.settings.width, before.settings.height, "keeps the shorter side");
    assert!(s.project.item(id).unwrap().name.contains("9:16"));
    // the same edit, with Auto Reframe following the sequence on each picture clip
    assert_eq!(q.video_tracks.len(), before.video_tracks.len());
    let mut pictures = 0;
    for (a, b) in q.video_tracks.iter().zip(&before.video_tracks) {
        assert_eq!(a.items.len(), b.items.len());
        for (x, y) in a.items.iter().zip(&b.items) {
            assert_eq!((x.start, x.duration, x.item), (y.start, y.duration, y.item), "same clips at the same times");
            if is_picture(&s, x) {
                pictures += 1;
                assert_eq!(choice(x, "aspect"), Some(0), "follows the sequence's aspect");
            } else {
                assert!(choice(x, "aspect").is_none(), "graphics and adjustment layers stay as they are");
            }
        }
    }
    assert!(pictures > 0);
    assert_eq!(r["reframed"].as_u64(), Some(pictures));
    assert_eq!(q.audio_tracks.len(), before.audio_tracks.len(), "the sound comes along");
    assert_eq!(seq(&s, src), before, "the source sequence does not change");
    // one undo step takes the copy away
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.project.item(id).is_none());
    assert_eq!(seq(&s, src), before);
}

#[test]
fn aspect_motion_and_name_options() {
    let mut s = demo();
    let src = s.state.active_sequence.unwrap();
    let r = s.execute("sequence.autoReframe", json!({"aspect": "1:1", "motion": "faster", "name": "Square"})).unwrap();
    let id = ItemId(r["sequence"].as_u64().unwrap());
    let q = seq(&s, id);
    assert_eq!(q.settings.width, q.settings.height);
    assert_eq!(s.project.item(id).unwrap().name, "Square");
    let reframed: Vec<&TrackItem> = q.video_tracks.iter().flat_map(|t| &t.items).filter(|it| choice(it, "aspect").is_some()).collect();
    assert!(!reframed.is_empty());
    assert!(reframed.iter().all(|it| choice(it, "preset") == Some(2)), "Faster Motion");
    // a sequence named by id, not the active one
    let r = s.execute("sequence.autoReframe", json!({"sequence": src.0, "aspect": "4:5"})).unwrap();
    let q = seq(&s, ItemId(r["sequence"].as_u64().unwrap()));
    assert!(q.settings.height > q.settings.width && q.settings.height < q.settings.width * 2, "4:5");
}

#[test]
fn bad_options_are_errors_and_change_nothing() {
    let mut s = demo();
    let count = s.project.sequences().count();
    for p in [json!({"aspect": "2:1"}), json!({"motion": "fast"}), json!({"name": " "}), json!({"sequence": 999_999})] {
        assert!(s.execute("sequence.autoReframe", p.clone()).is_err(), "{p}");
    }
    assert_eq!(s.project.sequences().count(), count);
    assert!(Session::default().execute("sequence.autoReframe", json!({})).is_err(), "no sequence");
}

#[test]
fn what_sat_in_the_middle_of_the_old_frame_lands_in_the_middle_of_the_new_one() {
    use filmcraft_geom::Vec2;
    use filmcraft_time::Tick;
    let mut s = demo();
    let src = s.state.active_sequence.unwrap();
    let before = seq(&s, src);
    let r = s.execute("sequence.autoReframe", json!({})).unwrap();
    let q = seq(&s, ItemId(r["sequence"].as_u64().unwrap()));
    let middle = |q: &Sequence| Vec2::new(q.settings.width as f64 / 2.0, q.settings.height as f64 / 2.0);
    let near = |a: Vec2, b: Vec2| (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() < 0.5;
    let mut centred = 0;
    for (a, b) in q.video_tracks.iter().flat_map(|t| &t.items).zip(before.video_tracks.iter().flat_map(|t| &t.items)) {
        let Some(size) = filmcraft_render::source_size(&s.project, a.item).filter(|_| choice(a, "aspect").is_some()) else { continue };
        // Auto Reframe puts the subject at the source's centre: where the layer places that point
        let c = Vec2::new(size.0 as f64 / 2.0, size.1 as f64 / 2.0);
        if !near(filmcraft_render::motion_matrix(&before, b, size, None, Tick::ZERO).apply(c), middle(&before)) {
            continue;
        }
        centred += 1;
        let m = filmcraft_render::layer_matrix(&s.project, &q, a, size, None, Tick::ZERO);
        assert!(near(m.apply(c), middle(&q)), "{}: the subject lands at {:?}, not in the middle {:?}", a.name, m.apply(c), middle(&q));
        // and the picture covers the whole new frame
        let inv = m.inverse().unwrap();
        let (w, h) = (q.settings.width as f64, q.settings.height as f64);
        for corner in [Vec2::new(0.0, 0.0), Vec2::new(w, 0.0), Vec2::new(0.0, h), Vec2::new(w, h)].map(|p| inv.apply(p)) {
            assert!(
                corner.x > -0.5 && corner.y > -0.5 && corner.x < size.0 as f64 + 0.5 && corner.y < size.1 as f64 + 0.5,
                "{}: a corner shows {corner:?}, off the picture",
                a.name
            );
        }
    }
    assert!(centred > 0, "the demo has picture clips in the middle of the frame");
}
