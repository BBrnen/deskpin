//! Pure deterministic Bento layout geometry (grid snapping, anti-collision solver, non-overlapping
//! placement for new and temporary Bentos) and motion curves (cooldown shake and entrance easing).

use std::f32::consts::TAU;

use crate::config::{MAX_BENTO_H, MAX_BENTO_W, MIN_BENTO_H, MIN_BENTO_W, clamp_to_work_area};

pub const DEFAULT_SNAP_GRID_PX: u32 = 16;
pub const BENTO_GAP: i32 = 16;

/// Duration of the damped horizontal shake when re-clicking a tile during launch cooldown.
pub const SHAKE_DURATION_SECS: f64 = 0.32;
/// Duration of the entrance animation for the temporary newly-installed Bento.
pub const MORPH_DURATION_SECS: f64 = 0.34;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BentoRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl BentoRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width as i32
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height as i32
    }
}

/// Snaps a signed coordinate to the nearest `grid` multiple (no-op when `grid <= 1`).
pub fn snap_i32(val: i32, grid: u32) -> i32 {
    if grid <= 1 {
        return val;
    }
    let g = grid as f64;
    ((val as f64 / g).round() as i32) * (grid as i32)
}

/// Snaps an unsigned dimension to the nearest `grid` multiple, clamped to `min..=max`.
pub fn snap_u32(val: u32, grid: u32, min: u32, max: u32) -> u32 {
    let clamped = val.clamp(min, max);
    if grid <= 1 {
        return clamped;
    }
    let snapped = ((clamped as f64 / grid as f64).round() as u32).saturating_mul(grid);
    snapped.clamp(min, max)
}

/// Snaps a Bento rectangle to `grid` (relative to `work` origin) and clamps it cleanly inside `work`.
pub fn snap_and_clamp_rect(rect: BentoRect, work: (i32, i32, i32, i32), grid: u32) -> BentoRect {
    let work_w = (work.2 - work.0).max(MIN_BENTO_W as i32) as u32;
    let work_h = (work.3 - work.1).max(MIN_BENTO_H as i32) as u32;
    let w = snap_u32(rect.width, grid, MIN_BENTO_W, work_w.min(MAX_BENTO_W));
    let h = snap_u32(rect.height, grid, MIN_BENTO_H, work_h.min(MAX_BENTO_H));
    let sx = work.0 + snap_i32(rect.x - work.0, grid);
    let sy = work.1 + snap_i32(rect.y - work.1, grid);
    let (cx, cy, cw, ch) = clamp_to_work_area(work, sx, sy, w, h);
    BentoRect::new(cx, cy, cw, ch)
}

/// Returns `true` when two Bentos overlap or violate the minimum separation `gap`.
pub fn rects_collide(a: BentoRect, b: BentoRect, gap: i32) -> bool {
    a.x < b.right() + gap
        && a.right() + gap > b.x
        && a.y < b.bottom() + gap
        && a.bottom() + gap > b.y
}

fn collides_any(cand: BentoRect, others: &[BentoRect], skip: Option<usize>) -> bool {
    others
        .iter()
        .enumerate()
        .any(|(i, &other)| Some(i) != skip && rects_collide(cand, other, BENTO_GAP))
}

fn dist_sq(a: BentoRect, b: BentoRect) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    dx * dx + dy * dy
}

fn inside_work(r: BentoRect, work: (i32, i32, i32, i32)) -> bool {
    r.x >= work.0 && r.y >= work.1 && r.right() <= work.2 && r.bottom() <= work.3
}

/// Finds the closest grid-aligned position inside `work` for `desired` that does not overlap any
/// rectangle in `others` (ignoring `skip`).
fn find_nearest_free(
    desired: BentoRect,
    others: &[BentoRect],
    skip: Option<usize>,
    work: (i32, i32, i32, i32),
    grid: u32,
) -> Option<BentoRect> {
    let base = snap_and_clamp_rect(desired, work, grid);
    if !collides_any(base, others, skip) {
        return Some(base);
    }

    let step = (grid.max(16)) as i32;
    let mut best: Option<(i64, BentoRect)> = None;
    let mut consider = |x: i32, y: i32| {
        let sx = work.0 + snap_i32(x - work.0, grid);
        let sy = work.1 + snap_i32(y - work.1, grid);
        let cand = BentoRect::new(sx, sy, base.width, base.height);
        if inside_work(cand, work) && !collides_any(cand, others, skip) {
            let d = dist_sq(cand, base);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, cand));
            }
        }
    };

    // Fast exact edge-adjacent candidates around every obstacle first.
    for (i, &obs) in others.iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        let xs = [
            obs.x - base.width as i32 - BENTO_GAP,
            obs.right() + BENTO_GAP,
            obs.x,
            base.x,
        ];
        let ys = [
            obs.y - base.height as i32 - BENTO_GAP,
            obs.bottom() + BENTO_GAP,
            obs.y,
            base.y,
        ];
        for &x in &xs {
            for &y in &ys {
                consider(x, y);
            }
        }
    }

    // Full work-area grid scan at `step` increments (tiny: ~120x65 worst case, <0.2 ms) so we
    // always find a true global closest free spot even in tightly packed layouts.
    let max_x = work.2 - base.width as i32;
    let max_y = work.3 - base.height as i32;
    if max_x >= work.0 && max_y >= work.1 {
        let mut y = work.1;
        while y <= max_y {
            let mut x = work.0;
            while x <= max_x {
                consider(x, y);
                x += step;
            }
            // Also check exact right edge alignment.
            if max_x > work.0 {
                consider(max_x, y);
            }
            y += step;
        }
        if max_y > work.1 {
            let mut x = work.0;
            while x <= max_x {
                consider(x, max_y);
                x += step;
            }
            consider(max_x, max_y);
        }
    }

    best.map(|(_, r)| r)
}

/// Resolves overlaps after `rects[moved_idx]` was moved or resized inside `work`.
/// Keeps `rects[moved_idx]` where the admin put it whenever possible, automatically pushing
/// colliding Bentos along the shortest escape axis (or nearest grid-aligned free spot) so no two
/// Bentos ever overlap or clip each other.
pub fn resolve_bento_collisions(
    moved_idx: usize,
    rects: &mut [BentoRect],
    work: (i32, i32, i32, i32),
    grid: u32,
) {
    if rects.is_empty() || moved_idx >= rects.len() {
        return;
    }
    let originals: Vec<BentoRect> = rects.to_vec();
    rects[moved_idx] = snap_and_clamp_rect(rects[moved_idx], work, grid);
    if rects.len() == 1 {
        return;
    }

    // Iterative shortest-axis push for colliding Bentos (cascades cleanly across 3+ Bentos).
    for _pass in 0..16 {
        let mut any_moved = false;
        for j in 0..rects.len() {
            if j == moved_idx {
                continue;
            }
            if !collides_any(rects[j], rects, Some(j)) {
                continue;
            }
            // Prefer pushing away from the colliding blocker along the shortest legal axis.
            let mut pushed: Option<(i64, BentoRect)> = None;
            for (k, &obs) in rects.iter().enumerate() {
                if k == j || !rects_collide(rects[j], obs, BENTO_GAP) {
                    continue;
                }
                let candidates = [
                    (obs.right() + BENTO_GAP, rects[j].y),
                    (obs.x - rects[j].width as i32 - BENTO_GAP, rects[j].y),
                    (rects[j].x, obs.bottom() + BENTO_GAP),
                    (rects[j].x, obs.y - rects[j].height as i32 - BENTO_GAP),
                ];
                for (cx, cy) in candidates {
                    let cand = snap_and_clamp_rect(
                        BentoRect::new(cx, cy, rects[j].width, rects[j].height),
                        work,
                        grid,
                    );
                    if !rects_collide(cand, obs, BENTO_GAP)
                        && !rects_collide(cand, rects[moved_idx], BENTO_GAP)
                    {
                        let d = dist_sq(cand, originals[j]);
                        if pushed.is_none_or(|(bd, _)| d < bd) {
                            pushed = Some((d, cand));
                        }
                    }
                }
            }
            if let Some((_, best)) = pushed
                && best != rects[j]
            {
                rects[j] = best;
                any_moved = true;
            } else if let Some(free) = find_nearest_free(originals[j], rects, Some(j), work, grid)
                && free != rects[j]
            {
                rects[j] = free;
                any_moved = true;
            }
        }
        if !any_moved {
            break;
        }
    }

    // Final sweep: guarantee zero residual overlaps for any non-moved Bento, then moved_idx itself.
    for j in 0..rects.len() {
        if j != moved_idx
            && collides_any(rects[j], rects, Some(j))
            && let Some(free) = find_nearest_free(originals[j], rects, Some(j), work, grid)
        {
            rects[j] = free;
        }
    }
    if collides_any(rects[moved_idx], rects, Some(moved_idx))
        && let Some(free) = find_nearest_free(rects[moved_idx], rects, Some(moved_idx), work, grid)
    {
        rects[moved_idx] = free;
    }
}

/// Places a new or temporary Bento as close as possible to `desired` inside `work` without moving
/// any `fixed` Bentos and without overlapping them.
pub fn place_without_overlap(
    desired: BentoRect,
    fixed: &[BentoRect],
    work: (i32, i32, i32, i32),
    grid: u32,
) -> BentoRect {
    let base = snap_and_clamp_rect(desired, work, grid);
    if let Some(free) = find_nearest_free(base, fixed, None, work, grid) {
        return free;
    }
    // If desktop is nearly full, try compact fallback size down to MIN_BENTO_W x MIN_BENTO_H.
    let compact = BentoRect::new(
        base.x,
        base.y,
        base.width.clamp(MIN_BENTO_W, MIN_BENTO_W + 64),
        base.height.clamp(MIN_BENTO_H, MIN_BENTO_H + 40),
    );
    find_nearest_free(compact, fixed, None, work, grid).unwrap_or(base)
}

/// Computes the centered, collision-free rectangle for the temporary newly-installed Bento.
pub fn temp_bento_rect(
    shortcut_count: usize,
    icon_size: u32,
    fixed: &[BentoRect],
    work: (i32, i32, i32, i32),
    grid: u32,
) -> BentoRect {
    let n = shortcut_count.max(1);
    let cols = n.clamp(1, 5) as u32;
    let rows = (n as u32).div_ceil(cols).clamp(1, 3);
    let tile_w = (icon_size + 46).clamp(88, 148);
    let tile_h = icon_size + 48;
    let desired_w = (32 + cols * tile_w + cols.saturating_sub(1) * 10 + 16).clamp(380, 720);
    let desired_h = (92 + rows * tile_h + rows.saturating_sub(1) * 10).clamp(MIN_BENTO_H, 460);
    let center_x = work.0 + ((work.2 - work.0) - desired_w as i32) / 2;
    let center_y = work.1 + ((work.3 - work.1) - desired_h as i32) / 2;
    place_without_overlap(
        BentoRect::new(center_x, center_y, desired_w, desired_h),
        fixed,
        work,
        grid,
    )
}

/// Damped horizontal shake curve (~320 ms) when re-clicking a tile during cooldown.
/// Returns horizontal point offset (0.0 once settled).
pub fn cooldown_shake_offset_x(elapsed_secs: f64) -> f32 {
    if !(0.0..SHAKE_DURATION_SECS).contains(&elapsed_secs) {
        return 0.0;
    }
    let t_norm = (elapsed_secs / SHAKE_DURATION_SECS) as f32;
    (t_norm * 3.0 * TAU).sin() * (-t_norm * 6.0).exp() * 6.0
}

/// Strong ease-out curve (`cubic-bezier(0.23, 1, 0.32, 1)`).
pub fn emil_ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    // Newton solve cubic-bezier x(u) = t for P1=(0.23, 1.0), P2=(0.32, 1.0), then evaluate y(u).
    let mut u = t;
    for _ in 0..5 {
        let inv = 1.0 - u;
        let x = 3.0 * inv * inv * u * 0.23 + 3.0 * inv * u * u * 0.32 + u * u * u;
        let dx =
            3.0 * inv * inv * 0.23 + 6.0 * inv * u * (0.32 - 0.23) + 3.0 * u * u * (1.0 - 0.32);
        if dx.abs() < 1e-6 {
            break;
        }
        u = (u - (x - t) / dx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    (3.0 * inv * inv * u + 3.0 * inv * u * u + u * u * u).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK_1080P: (i32, i32, i32, i32) = (0, 0, 1920, 1040);

    #[test]
    fn grid_snapping_rounds_cleanly_and_respects_disabled() {
        assert_eq!(snap_i32(7, 16), 0);
        assert_eq!(snap_i32(8, 16), 16);
        assert_eq!(snap_i32(25, 16), 32);
        assert_eq!(snap_i32(25, 0), 25);
        assert_eq!(snap_u32(485, 16, MIN_BENTO_W, MAX_BENTO_W), 480);
        assert_eq!(snap_u32(490, 16, MIN_BENTO_W, MAX_BENTO_W), 496);
    }

    #[test]
    fn touching_edge_to_edge_violates_gap_and_is_separated() {
        let mut rects = [
            BentoRect::new(64, 64, 480, 320),
            BentoRect::new(544, 64, 480, 320), // touching right edge (gap = 0 < 16)
        ];
        assert!(rects_collide(rects[0], rects[1], BENTO_GAP));
        resolve_bento_collisions(0, &mut rects, WORK_1080P, 16);
        assert!(!rects_collide(rects[0], rects[1], BENTO_GAP));
        assert!(inside_work(rects[0], WORK_1080P));
        assert!(inside_work(rects[1], WORK_1080P));
    }

    #[test]
    fn moving_bento_a_onto_b_pushes_b_cleanly_without_overlap() {
        let mut rects = [
            BentoRect::new(160, 160, 512, 352), // moved onto B
            BentoRect::new(160, 160, 512, 352),
        ];
        resolve_bento_collisions(0, &mut rects, WORK_1080P, 16);
        assert_eq!(rects[0], BentoRect::new(160, 160, 512, 352));
        assert!(!rects_collide(rects[0], rects[1], BENTO_GAP));
        assert_eq!(rects[1].x % 16, 0);
        assert_eq!(rects[1].y % 16, 0);
    }

    #[test]
    fn resizing_bento_a_into_b_pushes_b_and_cascades_across_three_bentos() {
        let mut rects = [
            BentoRect::new(64, 64, 640, 384),  // expanded right into B
            BentoRect::new(544, 64, 416, 384), // collides with A
            BentoRect::new(976, 64, 416, 384), // right behind B -> cascade push
        ];
        resolve_bento_collisions(0, &mut rects, WORK_1080P, 16);
        for i in 0..rects.len() {
            assert!(inside_work(rects[i], WORK_1080P), "rect {i} out of bounds");
            for j in (i + 1)..rects.len() {
                assert!(
                    !rects_collide(rects[i], rects[j], BENTO_GAP),
                    "rects {i} and {j} still collide: {:?} vs {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
    }

    #[test]
    fn work_area_boundary_clamping_keeps_pushed_bentos_on_screen() {
        let mut rects = [
            BentoRect::new(1400, 64, 512, 352),
            BentoRect::new(1400, 64, 512, 352),
        ];
        resolve_bento_collisions(0, &mut rects, WORK_1080P, 16);
        assert!(inside_work(rects[0], WORK_1080P));
        assert!(inside_work(rects[1], WORK_1080P));
        assert!(!rects_collide(rects[0], rects[1], BENTO_GAP));
    }

    #[test]
    fn feature_c_centered_temp_popup_avoids_existing_center_bento() {
        let fixed = [
            BentoRect::new(608, 288, 720, 480), // occupies center of 1920x1040
            BentoRect::new(64, 64, 480, 352),
        ];
        let popup = temp_bento_rect(3, 56, &fixed, WORK_1080P, 16);
        assert!(inside_work(popup, WORK_1080P));
        for &b in &fixed {
            assert!(
                !rects_collide(popup, b, BENTO_GAP),
                "popup {popup:?} overlapped permanent bento {b:?}"
            );
        }
    }

    #[test]
    fn cooldown_shake_and_morph_curves_stay_bounded_and_settle_to_exact_endpoints() {
        assert_eq!(cooldown_shake_offset_x(-0.1), 0.0);
        assert_eq!(cooldown_shake_offset_x(0.0), 0.0);
        assert!(cooldown_shake_offset_x(0.025).abs() > 1.5);
        assert!(cooldown_shake_offset_x(0.28).abs() < 0.5);
        assert_eq!(cooldown_shake_offset_x(SHAKE_DURATION_SECS), 0.0);
        assert_eq!(cooldown_shake_offset_x(1.0), 0.0);

        assert_eq!(emil_ease_out(0.0), 0.0);
        assert!(emil_ease_out(0.5) > 0.8);
        assert_eq!(emil_ease_out(1.0), 1.0);
    }
}
