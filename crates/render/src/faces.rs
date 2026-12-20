//! Face finding for Auto Reframe: the SeetaFace frontal face detector (a funnel-structured cascade,
//! through the `rustface` crate) on a small grey copy of a frame.
//!
//! The model (`assets/seeta_fd_frontal_v1.0.bin`, BSD-2-Clause, 1.2 MB) is built into the binary,
//! so nothing is downloaded. It is read once; each thread keeps a detector of its own. Faces
//! narrower than [`MIN_FACE_PX`] pixels of the analysed copy are not looked for, so the width the
//! caller analyses at sets the smallest face found ([`ANALYSIS_WIDTH`] for Auto Reframe: faces at
//! least about 5 % of the frame's width).

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use rustface::{Detector, ImageData, Model};

use crate::image::Image;
use crate::vfx::luma;

static MODEL_BYTES: &[u8] = include_bytes!("../assets/seeta_fd_frontal_v1.0.bin");

/// Width (pixels) Auto Reframe analyses a frame at to find faces.
pub const ANALYSIS_WIDTH: f32 = 384.0;
/// The smallest face looked for, in pixels of the analysed image (the detector's own minimum).
pub const MIN_FACE_PX: u32 = 20;
/// Detections scoring under this are dropped (the detector's usual setting).
const SCORE_THRESHOLD: f64 = 2.0;

/// A face found in a frame: its centre and width as fractions of the frame's width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
}

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| rustface::read_model(MODEL_BYTES).ok()).as_ref()
}

thread_local! {
    static DETECTOR: RefCell<Option<Box<dyn Detector>>> = const { RefCell::new(None) };
}

/// The faces in an 8-bit grey image of `w` x `h` pixels (row-major), best first. Empty when the
/// image is too small to hold a face or the model can't be read.
pub fn find(gray: &[u8], w: usize, h: usize) -> Vec<Face> {
    let min = MIN_FACE_PX as usize * 2;
    if w < min || h < min || gray.len() != w * h || w > u32::MAX as usize || h > u32::MAX as usize {
        return Vec::new();
    }
    let Some(model) = model() else { return Vec::new() };
    DETECTOR.with(|d| {
        let mut d = d.borrow_mut();
        let det = d.get_or_insert_with(|| {
            let mut det = rustface::create_detector_with_model(model.clone());
            det.set_min_face_size(MIN_FACE_PX);
            det.set_score_thresh(SCORE_THRESHOLD);
            det.set_pyramid_scale_factor(0.8);
            det.set_slide_window_step(4, 4);
            det
        });
        let img = ImageData::new(gray, w as u32, h as u32);
        // the detector checks its input with panics; a frame it can't take is a frame with no face
        let Ok(found) = catch_unwind(AssertUnwindSafe(|| det.detect(&img))) else {
            *d = None;
            return Vec::new();
        };
        let (fw, fh) = (w as f32, h as f32);
        let mut faces: Vec<Face> = found
            .iter()
            .map(|f| {
                let b = f.bbox();
                let (bw, bh) = (b.width() as f32, b.height() as f32);
                Face { x: (b.x() as f32 + bw / 2.0) / fw, y: (b.y() as f32 + bh / 2.0) / fh, w: bw / fw, h: bh / fh, score: f.score() as f32 }
            })
            .filter(|f| f.x.is_finite() && f.y.is_finite() && f.score.is_finite())
            .collect();
        faces.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
        faces
    })
}

/// How much a face counts: the nearer (bigger) and the surer, the more.
fn weight(f: &Face) -> f32 {
    f.w * f.h * f.score.max(0.0)
}

/// The 8-bit grey (sRGB-encoded luma) of a linear-light image.
pub fn gray(img: &Image) -> Vec<u8> {
    img.px.chunks_exact(4).map(|p| (filmcraft_color::linear_to_srgb(luma([p[0], p[1], p[2]]).clamp(0.0, 1.0)) * 255.0).round() as u8).collect()
}

/// The centre (fractions of the frame) of the main face of `img`: the biggest and surest one.
/// `None` when it shows no face.
pub fn main_face(img: &Image) -> Option<(f32, f32)> {
    find(&gray(img), img.w, img.h).first().map(|f| (f.x, f.y))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The sRGB grey level (0–255) at (`x`, `y`) of a plain drawn face of width `fw` centred at
    /// (`cx`, `cy`) on gently striped ground: a light oval with dark eyes, brows, nose shadow, mouth
    /// and hair. The detector takes it for a face.
    pub(crate) fn drawn_face_level(x: f32, y: f32, cx: f32, cy: f32, fw: f32) -> f32 {
        let (u, v) = ((x - cx) / fw, (y - cy) / (fw * 1.3));
        let mut val = 90.0 + 40.0 * (x * 0.05).sin();
        let oval = (u / 0.5).powi(2) + (v / 0.5).powi(2);
        let blob = |bx: f32, by: f32, rx: f32, ry: f32| ((u - bx) / rx).powi(2) + ((v - by) / ry).powi(2);
        if oval < 1.0 {
            val = 185.0 - 25.0 * oval;
            for (bx, by, rx, ry, dark) in [
                (-0.18, -0.08, 0.09, 0.045, 120.0),
                (0.18, -0.08, 0.09, 0.045, 120.0),
                (-0.18, -0.2, 0.11, 0.02, 90.0),
                (0.18, -0.2, 0.11, 0.02, 90.0),
                (0.0, 0.1, 0.05, 0.04, 45.0),
                (0.0, 0.25, 0.13, 0.03, 100.0),
            ] {
                let d = blob(bx, by, rx, ry);
                if d < 1.0 {
                    val -= dark * (1.0 - d);
                }
            }
        }
        if v < -0.32 && (u / 0.55).powi(2) + ((v + 0.1) / 0.5).powi(2) < 1.0 {
            val = 40.0;
        }
        val.clamp(0.0, 255.0)
    }

    fn drawn_face(w: usize, h: usize, cx: f32, cy: f32, fw: f32) -> Vec<u8> {
        (0..w * h).map(|i| drawn_face_level((i % w) as f32, (i / w) as f32, cx, cy, fw) as u8).collect()
    }

    #[test]
    fn finds_a_drawn_face_where_it_is() {
        let (w, h) = (384, 216);
        let faces = find(&drawn_face(w, h, 280.0, 100.0, 60.0), w, h);
        let f = faces.first().expect("a face");
        assert!((f.x - 280.0 / w as f32).abs() < 0.05 && (f.y - 100.0 / h as f32).abs() < 0.1, "{faces:?}");
    }

    #[test]
    fn no_face_in_stripes_or_in_images_too_small_or_inconsistent() {
        let (w, h) = (384, 216);
        let stripes: Vec<u8> = (0..w * h).map(|i| (90.0 + 40.0 * ((i % w) as f32 * 0.05).sin()) as u8).collect();
        assert!(find(&stripes, w, h).is_empty());
        assert!(find(&[128; 30 * 30], 30, 30).is_empty());
        assert!(find(&[128; 10], 384, 216).is_empty());
        assert!(find(&[], 0, 0).is_empty());
    }
}
