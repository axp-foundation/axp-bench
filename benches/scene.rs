use std::hint::black_box;
use std::task::{Context, Poll, Waker};

use axp_cu_core::{DirtyRect, PixelFormat, RawFrame};
use axp_cu_reactive::{
    ActionPolicy, BoundingBox, LabelMatchPolicy, OcrBox, PolicyState, SceneConfig, SceneInput,
    analyze_scene, candidates_from_ocr, merge_candidates,
};
use fluxbench::prelude::*;
use fluxbench::{TrackingAllocator, bench, verify};

#[global_allocator]
static GLOBAL: TrackingAllocator = TrackingAllocator;

fn make_1080p_modal_frame() -> RawFrame {
    let w = 1920usize;
    let h = 1080usize;
    let mut bytes = vec![110u8; w * h * 3]; // dimmed backdrop

    // Top dark chrome (y < 110)
    for y in 0..110 {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            bytes[idx] = 32;
            bytes[idx + 1] = 32;
            bytes[idx + 2] = 36;
        }
    }
    // Bottom dark player/taskbar (y >= 960)
    for y in 960..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            bytes[idx] = 28;
            bytes[idx + 1] = 28;
            bytes[idx + 2] = 32;
        }
    }
    // Left dark sidebar ad (x in 60..420, y in 340..720)
    for y in 340..720 {
        for x in 60..420 {
            let idx = (y * w + x) * 3;
            bytes[idx] = 35;
            bytes[idx + 1] = 45;
            bytes[idx + 2] = 40;
        }
    }
    // Bright centered modal card (x in 640..1280, y in 320..760)
    for y in 320..760 {
        for x in 640..1280 {
            let idx = (y * w + x) * 3;
            bytes[idx] = 236;
            bytes[idx + 1] = 232;
            bytes[idx + 2] = 222;
        }
    }
    // Filled primary button inside modal (x in 720..1200, y in 560..625)
    for y in 560..625 {
        for x in 720..1200 {
            let idx = (y * w + x) * 3;
            let border = y <= 562 || y >= 623 || x <= 722 || x >= 1198;
            if border {
                bytes[idx] = 30;
                bytes[idx + 1] = 25;
                bytes[idx + 2] = 20;
            } else {
                bytes[idx] = 152;
                bytes[idx + 1] = 138;
                bytes[idx + 2] = 122;
            }
        }
    }

    RawFrame {
        width: w as u32,
        height: h as u32,
        format: PixelFormat::Rgb8,
        bytes,
        display: None,
    }
}

fn make_1080p_normal_frame() -> RawFrame {
    let w = 1920usize;
    let h = 1080usize;
    let mut bytes = vec![242u8; w * h * 3];
    for y in 0..100 {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            bytes[idx] = 228;
            bytes[idx + 1] = 230;
            bytes[idx + 2] = 234;
        }
    }
    RawFrame {
        width: w as u32,
        height: h as u32,
        format: PixelFormat::Rgb8,
        bytes,
        display: None,
    }
}

fn sample_modal_ocr_boxes() -> Vec<OcrBox> {
    let mut boxes = vec![
        OcrBox {
            text: "play2048.co".into(),
            bbox: BoundingBox {
                x: 220.0,
                y: 42.0,
                width: 140.0,
                height: 24.0,
            },
            confidence: 0.98,
        },
        OcrBox {
            text: "New Game".into(),
            bbox: BoundingBox {
                x: 1180.0,
                y: 160.0,
                width: 140.0,
                height: 42.0,
            },
            confidence: 0.96,
        },
        OcrBox {
            text: "Trade Now".into(),
            bbox: BoundingBox {
                x: 110.0,
                y: 620.0,
                width: 150.0,
                height: 40.0,
            },
            confidence: 0.97,
        },
        OcrBox {
            text: "New Game".into(),
            bbox: BoundingBox {
                x: 840.0,
                y: 380.0,
                width: 240.0,
                height: 48.0,
            },
            confidence: 0.99,
        },
        OcrBox {
            text: "Start New Game".into(),
            bbox: BoundingBox {
                x: 720.0,
                y: 560.0,
                width: 480.0,
                height: 65.0,
            },
            confidence: 0.99,
        },
        OcrBox {
            text: "Cancel".into(),
            bbox: BoundingBox {
                x: 720.0,
                y: 650.0,
                width: 480.0,
                height: 65.0,
            },
            confidence: 0.99,
        },
    ];
    for i in 0..14 {
        boxes.push(OcrBox {
            text: format!("Item {i}"),
            bbox: BoundingBox {
                x: 500.0 + (i % 5) as f32 * 180.0,
                y: 220.0 + (i / 5) as f32 * 48.0,
                width: 110.0,
                height: 26.0,
            },
            confidence: 0.95,
        });
    }
    boxes
}

#[bench(group = "scene", severity = "critical", budget = "5ms")]
fn scene_analyze_modal_1080p(b: &mut Bencher) {
    let frame = make_1080p_modal_frame();
    let base_cands = candidates_from_ocr(&sample_modal_ocr_boxes(), None);
    let config = SceneConfig::default();
    let dirty = [DirtyRect {
        x: 640,
        y: 320,
        width: 640,
        height: 440,
    }];
    let input = SceneInput {
        frame: Some(&frame),
        dirty_rects: &dirty,
        active_window: None,
        cursor: None,
    };

    b.iter(|| {
        let scene = analyze_scene(&input, base_cands.clone(), &config);
        debug_assert!(scene.modal_detected);
        black_box(scene)
    });
}

#[bench(group = "scene", budget = "5ms")]
fn scene_analyze_normal_1080p(b: &mut Bencher) {
    let frame = make_1080p_normal_frame();
    let mut boxes = Vec::with_capacity(50);
    for i in 0..50 {
        boxes.push(OcrBox {
            text: format!("Control {i}"),
            bbox: BoundingBox {
                x: 60.0 + (i % 10) as f32 * 175.0,
                y: 120.0 + (i / 10) as f32 * 160.0,
                width: 120.0,
                height: 28.0,
            },
            confidence: 0.96,
        });
    }
    let base_cands = candidates_from_ocr(&boxes, None);
    let config = SceneConfig::default();
    let input = SceneInput {
        frame: Some(&frame),
        dirty_rects: &[],
        active_window: None,
        cursor: None,
    };

    b.iter(|| {
        let scene = analyze_scene(&input, base_cands.clone(), &config);
        debug_assert!(!scene.modal_detected);
        black_box(scene)
    });
}

#[bench(group = "scene", budget = "5ms")]
fn scene_tier0_modal_disambiguation(b: &mut Bencher) {
    let frame = make_1080p_modal_frame();
    let boxes = sample_modal_ocr_boxes();
    let config = SceneConfig::default();
    let input = SceneInput {
        frame: Some(&frame),
        dirty_rects: &[],
        active_window: None,
        cursor: None,
    };
    let policy = LabelMatchPolicy;
    let waker = Waker::noop();

    b.iter(|| {
        let ocr_cands = candidates_from_ocr(&boxes, None);
        let merged = merge_candidates(Vec::new(), ocr_cands, 0.5);
        let scene = analyze_scene(&input, merged, &config);
        let state = PolicyState::new("Start New Game").with_frame(&frame);
        let mut cx = Context::from_waker(waker);
        let mut fut = policy.decide(&state, &scene.candidates);
        let decision = match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(d)) => d,
            _ => unreachable!("LabelMatchPolicy resolves synchronously"),
        };
        debug_assert_eq!(
            decision
                .ranked_actions
                .first()
                .map(|a| a.candidate_id.as_str()),
            Some("ocr:4")
        );
        black_box(decision)
    });
}

#[bench(group = "scene", budget = "500us")]
fn scene_compact_lines_format(b: &mut Bencher) {
    let frame = make_1080p_modal_frame();
    let base_cands = candidates_from_ocr(&sample_modal_ocr_boxes(), None);
    let scene = analyze_scene(
        &SceneInput {
            frame: Some(&frame),
            dirty_rects: &[],
            active_window: None,
            cursor: None,
        },
        base_cands,
        &SceneConfig::default(),
    );

    b.iter(|| black_box(scene.to_compact_lines(8)));
}

#[allow(dead_code)]
#[verify(expr = "scene_analyze_modal_1080p < 5000000", severity = "critical")]
struct SceneModalUnder5Ms;

fn main() {
    if let Err(e) = fluxbench::run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
