use std::time::Duration;

use super::*;

/// 1 ms = 1_000 µs, so a window opened at `start` rolls once a point arrives at `start + 1_000`.
const HOP: Duration = Duration::from_millis(1);

fn pt(ts: i64, value: f64) -> Point {
    (ts, value).into()
}

fn pair(ts: &[i64], val: &[f64]) -> VecPair {
    (ts.to_vec(), val.to_vec())
}

/// Pushes each point in order and collects what `push` returns.
fn run(w: &mut Window, pts: &[(i64, f64)]) -> Vec<Option<VecPair>> {
    pts.iter().map(|&(ts, v)| w.push(pt(ts, v))).collect()
}

#[test]
fn first_point_starts_a_window_and_returns_none() {
    let mut w = Window::new(HOP);
    assert_eq!(w.push(pt(0, 1.0)), None);
}

#[test]
fn points_within_a_hop_accumulate_without_emitting() {
    let mut w = Window::new(HOP);
    for (ts, v) in [(0, 1.0), (100, 2.0), (999, 3.0)] {
        assert_eq!(
            w.push(pt(ts, v)),
            None,
            "ts {ts} is still inside the window"
        );
    }
}

/// The boundary is inclusive: `ts == start + hop` rolls, `ts == start + hop - 1` does not.
/// The first roll emits nothing because `prev` is still empty.
#[test]
fn point_at_the_hop_boundary_rolls() {
    let mut w = Window::new(HOP);
    w.push(pt(0, 1.0));
    w.push(pt(999, 2.0));
    assert_eq!(w.push(pt(1000, 3.0)), None, "first roll: prev is empty");

    // The new window starts at 1_000, so 1_999 is still inside it...
    assert_eq!(w.push(pt(1999, 4.0)), None);
    // ...and 2_000 rolls again, emitting prev ++ cur = [0, 999] ++ [1_000, 1_999].
    assert_eq!(
        w.push(pt(2000, 5.0)),
        Some(pair(&[0, 999, 1000, 1999], &[1.0, 2.0, 3.0, 4.0]))
    );
}

#[test]
fn each_roll_emits_the_previous_and_current_window_merged() {
    let mut w = Window::new(HOP);
    let out = run(
        &mut w,
        &[
            (0, 1.0),
            (100, 2.0),  // window A = [0, 100]
            (1000, 3.0), // roll 1: emits nothing
            (1500, 4.0), // window B = [1_000, 1_500]
            (2000, 5.0), // roll 2: emits A ++ B
            (2500, 6.0), // window C = [2_000, 2_500]
            (3000, 7.0), // roll 3: emits B ++ C
        ],
    );
    assert_eq!(
        out,
        vec![
            None,
            None,
            None,
            None,
            Some(pair(&[0, 100, 1000, 1500], &[1.0, 2.0, 3.0, 4.0])),
            None,
            Some(pair(&[1000, 1500, 2000, 2500], &[3.0, 4.0, 5.0, 6.0])),
        ]
    );
}

#[test]
fn a_point_far_past_the_hop_rolls_immediately() {
    let mut w = Window::new(HOP);
    w.push(pt(0, 1.0));
    assert_eq!(w.push(pt(10_000, 2.0)), None, "first roll: prev is empty");
    w.push(pt(10_500, 3.0));
    assert_eq!(
        w.push(pt(20_000, 4.0)),
        Some(pair(&[0, 10_000, 10_500], &[1.0, 2.0, 3.0]))
    );
}

#[test]
fn hop_is_taken_from_the_duration_in_micros() {
    let mut w = Window::new(Duration::from_secs(1)); // 1_000_000 µs
    w.push(pt(0, 1.0));
    assert_eq!(w.push(pt(999_999, 2.0)), None, "still inside one second");
    assert_eq!(
        w.push(pt(1_000_000, 3.0)),
        None,
        "boundary rolls, prev is empty"
    );
}

#[test]
fn default_window_has_a_zero_hop_so_every_point_rolls() {
    let mut w = Window::default();
    assert_eq!(w.push(pt(0, 1.0)), None);
    assert_eq!(w.push(pt(1, 2.0)), None, "first roll: prev is empty");
    assert_eq!(w.push(pt(2, 3.0)), Some(pair(&[0, 1], &[1.0, 2.0])));
}

/// Every pushed point must come back out in some emission — nothing dropped, nothing invented.
/// Interior windows are emitted twice (once as `cur`, once as `prev`), so compare deduplicated
/// pairs. The final point only rolls the last window out and stays in `cur`, so it's excluded.
#[test]
fn every_pushed_point_is_emitted_again() {
    // 100 points at irregular spacing; value derives from ts, so ts/val alignment is checked too.
    let pts: Vec<(i64, f64)> = (0..100).map(|i| (i * 137, i as f64 * 0.5)).collect();
    let flush = pts.last().unwrap().0 + HOP.as_micros() as i64;

    let mut w = Window::new(HOP);
    let mut emitted: Vec<(i64, f64)> = Vec::new();
    for &(ts, v) in pts.iter().chain(std::iter::once(&(flush, -1.0))) {
        if let Some((ts_out, val_out)) = w.push(pt(ts, v)) {
            emitted.extend(ts_out.into_iter().zip(val_out));
        }
    }

    // ts is unique per point, so sorting by it is a total order; f64 isn't Ord.
    emitted.sort_by(|a, b| a.0.cmp(&b.0));
    emitted.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(emitted, pts, "every pushed point must come out again");
}

/// Same as above but with no trailing flush point: the last window stays in `cur`
/// until `flush()` drains it, after which every pushed point must have come out.
#[test]
fn all_points_are_emitted_after_flush() {
    let pts: Vec<(i64, f64)> = (0..100).map(|i| (i * 137, i as f64 * 0.5)).collect();

    let mut w = Window::new(HOP);
    let mut emitted: Vec<(i64, f64)> = Vec::new();
    for &(ts, v) in &pts {
        if let Some((ts_out, val_out)) = w.push(pt(ts, v)) {
            emitted.extend(ts_out.into_iter().zip(val_out));
        }
    }
    if let Some((ts_out, val_out)) = w.flush() {
        emitted.extend(ts_out.into_iter().zip(val_out));
    }

    emitted.sort_by(|a, b| a.0.cmp(&b.0));
    emitted.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(
        emitted, pts,
        "every pushed point must come out, including the last window"
    );
}

#[test]
fn flush_emits_the_buffered_windows_merged_like_a_roll() {
    let mut w = Window::new(HOP);
    w.push(pt(0, 1.0));
    w.push(pt(100, 2.0)); // window A = [0, 100]
    assert_eq!(w.push(pt(1000, 3.0)), None, "first roll: prev is empty");
    w.push(pt(1500, 4.0)); // window B = [1_000, 1_500]
    assert_eq!(
        w.flush(),
        Some(pair(&[0, 100, 1000, 1500], &[1.0, 2.0, 3.0, 4.0]))
    );
    assert_eq!(w.flush(), None, "flush drains the window");
}

#[test]
fn flush_with_only_one_window_emits_it() {
    let mut w = Window::new(HOP);
    w.push(pt(0, 1.0));
    w.push(pt(100, 2.0));
    assert_eq!(w.flush(), Some(pair(&[0, 100], &[1.0, 2.0])));
}

#[test]
fn flush_on_an_empty_window_returns_none() {
    assert_eq!(Window::new(HOP).flush(), None);
}
