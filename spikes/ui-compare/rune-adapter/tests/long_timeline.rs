//! Long-timeline checks on Rune's variable-height virtual list: how accurate a
//! far jump is while most rows are unmeasured, and what a window resize costs
//! once many rows have measured heights. Run with `--release --nocapture`;
//! `UI_COMPARE_N` sets the timeline length.

use compare_core::engine::Command;
use rune::{Env, Runtime};
use rune_adapter::{State, view};
use std::collections::HashMap;
use std::time::Instant;

const VP: (f32, f32) = (1280.0, 800.0);

fn runtime() -> Runtime<State> {
    let mut rt = Runtime::new(State::new(840.0, 760.0), view, VP, Env::new(true, 2.0));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn offset(rt: &Runtime<State>) -> f64 {
    rt.scroll_offset_f64("timeline").map_or(0.0, |o| o.1)
}
fn extent(rt: &Runtime<State>) -> f64 {
    rt.scroll_max_f64("timeline").map_or(0.0, |o| o.1)
}

/// Mounted message rows as (id, top relative to the viewport, height).
fn rows(rt: &Runtime<State>) -> Vec<(u64, f32, f32)> {
    let els = rt.elements();
    let Some(vp) = els.iter().find(|e| e.key.as_deref() == Some("timeline")) else {
        return vec![];
    };
    els.iter()
        .filter_map(|e| {
            let id: u64 = e.key.as_deref()?.strip_prefix('m')?.parse().ok()?;
            Some((id, e.rect[1] - vp.rect[1], e.rect[3]))
        })
        .collect()
}

fn first_visible(rt: &Runtime<State>) -> Option<(u64, f32)> {
    rows(rt)
        .into_iter()
        .filter(|(_, top, h)| top + h > 0.0)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .map(|(id, top, _)| (id, top))
}

/// Scrolls by `delta` offset pixels (positive = towards the bottom). A positive
/// wheel delta moves towards the top (probed), and wheel gain is not exactly 1,
/// so this re-sends corrections until the offset is within 1 px of the goal.
fn jump(rt: &mut Runtime<State>, delta: f64) {
    let (x, y) = rt.find("timeline").expect("timeline");
    rt.pointer_move(x, y);
    let goal = (offset(rt) + delta).clamp(0.0, extent(rt));
    for _ in 0..6 {
        let err = goal - offset(rt);
        if err.abs() < 1.0 {
            break;
        }
        rt.wheel_xy(x, y, 0.0, -err as f32);
        settle(rt);
    }
}

/// Runs frames until the scroll offset stops changing (wheel input animates).
fn settle(rt: &mut Runtime<State>) {
    let mut last = f64::NAN;
    for _ in 0..240 {
        rt.frame(1.0 / 60.0);
        let o = offset(rt);
        if o == last {
            return;
        }
        last = o;
    }
}

/// Walks the whole list top to bottom in `step` px frames, then returns the
/// settled absolute top of every row plus the final scroll extent.
fn measure_truth(rt: &mut Runtime<State>, step: f64) -> (HashMap<u64, (f64, f64)>, f64) {
    jump(rt, -1.0e12);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    // First pass downward measures every row; the second records settled positions.
    for pass in 0..2 {
        jump(rt, -1.0e12);
        let mut seen = HashMap::new();
        let mut guard = 0;
        loop {
            let o = offset(rt);
            for (id, top, h) in rows(rt) {
                seen.insert(id, (o + top as f64, h as f64));
            }
            let before = o;
            jump(rt, step);
            guard += 1;
            if offset(rt) - before < 0.5 || guard > 200_000 {
                break;
            }
        }
        if pass == 1 {
            return (seen, extent(rt));
        }
    }
    unreachable!()
}

#[test]
fn far_jump_accuracy_and_stability() {
    let n = compare_core::engine::message_count();
    // Reference: all rows measured.
    let mut truth_rt = runtime();
    let (truth, true_extent) = measure_truth(&mut truth_rt, 600.0);

    println!(
        "N={n} rows_measured={} true_extent={true_extent:.0}px",
        truth.len()
    );
    println!(
        "fraction  est_extent  landed_id  expected_id  row_err  frac_err  idle_shift  scroll_jitter"
    );
    for f in [0.1, 0.25, 0.5, 0.75, 0.9] {
        // Fresh runtime: the list starts at the bottom, nearly nothing measured.
        let mut rt = runtime();
        let est = extent(&rt);
        let start = offset(&rt);
        jump(&mut rt, f * est - start);
        let landed = first_visible(&rt).expect("rows visible after jump");
        // The row a perfectly accurate scrollbar would show at this fraction.
        let target = f * true_extent;
        let expected = truth
            .iter()
            .filter(|(_, (top, h))| *top <= target && target < top + h)
            .map(|(id, _)| *id)
            .next()
            .unwrap_or(0);
        let (ttop, _) = truth[&landed.0];
        let frac_err = ttop / true_extent - f;
        // Idle stability: does the visible row move with no input?
        let o0 = first_visible(&rt).unwrap();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let o1 = first_visible(&rt).unwrap();
        let idle_shift = if o0.0 == o1.0 {
            (o1.1 - o0.1).abs()
        } else {
            f32::NAN
        };
        // Small scrolls: the visible anchor must move exactly by the wheel delta.
        let mut jitter = 0.0f32;
        for _ in 0..60 {
            let (id0, t0) = first_visible(&rt).unwrap();
            let off0 = offset(&rt);
            jump(&mut rt, 36.0);
            let off1 = offset(&rt);
            if let Some((_, t1)) = rows(&rt)
                .into_iter()
                .find(|r| r.0 == id0)
                .map(|r| (r.0, r.1))
            {
                let moved = (t0 - t1) as f64;
                jitter = jitter.max((moved - (off1 - off0)).abs() as f32);
            }
        }
        println!(
            "{f:>8.2}  {est:>10.0}  {:>9}  {expected:>11}  {:>7}  {frac_err:>+8.4}  {idle_shift:>10.2}  {jitter:>13.2}",
            landed.0,
            landed.0 as i64 - expected as i64
        );
    }
    println!("initial extent estimate error: {:+.1}%", {
        let rt = runtime();
        (extent(&rt) - true_extent) / true_extent * 100.0
    });
}

#[test]
fn resize_cost_with_measured_rows() {
    let mut rt = runtime();
    // Measure a large prefix of the list so many rows carry cached heights.
    let _ = measure_truth(&mut rt, 600.0);
    jump(&mut rt, -1.0e12);
    jump(&mut rt, 2.0e5);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    let steady: Vec<f64> = (0..60)
        .map(|_| {
            let t = Instant::now();
            rt.frame(1.0 / 60.0);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    let steady_med = median(steady);
    let before = first_visible(&rt).unwrap();

    println!(
        "rows before: {:?}",
        rows(&rt)
            .iter()
            .take(6)
            .map(|r| (r.0, r.2))
            .collect::<Vec<_>>()
    );
    let sum_before: f32 = rows(&rt).iter().map(|r| r.2).sum();
    let width_before = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("timeline"))
        .map(|e| e.rect[2]);
    // One-shot width change.
    rt.set_viewport((560.0, 800.0), 2.0);
    let one: Vec<f64> = (0..6)
        .map(|_| {
            let t = Instant::now();
            rt.frame(1.0 / 60.0);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    println!(
        "rows after: {:?}",
        rows(&rt)
            .iter()
            .take(6)
            .map(|r| (r.0, r.2))
            .collect::<Vec<_>>()
    );
    let sum_after: f32 = rows(&rt).iter().map(|r| r.2).sum();
    let width_after = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("timeline"))
        .map(|e| e.rect[2]);
    println!(
        "timeline width {width_before:?} -> {width_after:?}; mounted rows {} height sum {sum_before:.0} -> {sum_after:.0}",
        rows(&rt).len()
    );
    let after = rows(&rt).into_iter().find(|r| r.0 == before.0).map(|r| r.1);

    // Continuous drag: 80 frames of 6 px steps.
    let mut drag = vec![];
    let mut w = 560.0;
    for i in 0..80 {
        w += if i < 40 { -2.0 } else { 2.0 };
        rt.set_viewport((w, 800.0), 2.0);
        let t = Instant::now();
        rt.frame(1.0 / 60.0);
        drag.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let drag_max = drag.iter().cloned().fold(0.0, f64::max);
    let drag_med = median(drag);
    println!(
        "N={}  steady frame median {steady_med:.2} ms | resize first frames {:?} ms | anchor row {} top {:.1} -> {:?} | drag median {drag_med:.2} ms max {drag_max:.2} ms",
        compare_core::engine::message_count(),
        one.iter()
            .map(|v| (v * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        before.0,
        before.1,
        after.map(|a| (a * 10.0).round() / 10.0),
    );
    // Cached heights of rows that are not mounted are stale after a width change.
    // Compare the extent reported right after the change with the extent once the
    // whole list has been re-walked at the new width.
    let reported = extent(&rt);
    let (_, retrued) = measure_truth(&mut rt, 600.0);
    println!(
        "extent right after resize {reported:.0}px vs re-measured {retrued:.0}px ({:+.1}%)",
        (reported - retrued) / retrued * 100.0
    );
    let _ = Command::ScrollToBottom;
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}
