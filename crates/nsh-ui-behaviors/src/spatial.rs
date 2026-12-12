//! 2D geometric spatial navigation (cardinal arrow movement across grids,
//! toolbars, cards, and freeform canvases).

/// Cardinal movement direction in 2D screen coordinates (`+x` right, `+y` down).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpatialDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Axis-aligned bounding box in layout pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl SpatialRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }
}

/// Candidate focusable item with a bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct SpatialCandidate<K> {
    pub key: K,
    pub rect: SpatialRect,
    pub disabled: bool,
}

impl<K> SpatialCandidate<K> {
    pub fn new(key: K, rect: SpatialRect) -> Self {
        Self {
            key,
            rect,
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Finds the nearest enabled candidate in `direction` from `origin`.
///
/// Candidates strictly inside the 45-degree cone along the primary axis
/// (`lateral <= primary`) are preferred over off-cone candidates; within each
/// tier, distance is measured with 2x lateral weighting:
/// `hypot(primary, 2 * lateral)`.
pub fn nearest_in_direction<'a, K: PartialEq>(
    origin: SpatialRect,
    candidates: &'a [SpatialCandidate<K>],
    direction: SpatialDirection,
    exclude_key: Option<&K>,
) -> Option<&'a K> {
    let (ox, oy) = origin.center();
    let mut best_in_cone: Option<(f64, f64, &'a K)> = None;
    let mut best_fallback: Option<(f64, f64, &'a K)> = None;

    for cand in candidates {
        if cand.disabled {
            continue;
        }
        if exclude_key.is_some_and(|ex| ex == &cand.key) {
            continue;
        }
        let (cx, cy) = cand.rect.center();
        let (primary, lateral) = match direction {
            SpatialDirection::Right => (cx - ox, (cy - oy).abs()),
            SpatialDirection::Left => (ox - cx, (cy - oy).abs()),
            SpatialDirection::Down => (cy - oy, (cx - ox).abs()),
            SpatialDirection::Up => (oy - cy, (cx - ox).abs()),
        };
        if primary <= 0.0 {
            continue;
        }
        let weighted = primary.hypot(2.0 * lateral);
        let slot = if lateral <= primary {
            &mut best_in_cone
        } else {
            &mut best_fallback
        };
        let replace = match slot {
            None => true,
            Some((best_dist, best_lat, _)) => {
                weighted < *best_dist
                    || ((weighted - *best_dist).abs() <= f64::EPSILON && lateral < *best_lat)
            }
        };
        if replace {
            *slot = Some((weighted, lateral, &cand.key));
        }
    }

    best_in_cone.or(best_fallback).map(|(_, _, key)| key)
}

/// Moves focus from `current_key` in `direction` among `candidates`.
///
/// If `current_key` is `None` or not present, returns the first enabled
/// candidate's key.
pub fn spatial_move<'a, K: PartialEq>(
    candidates: &'a [SpatialCandidate<K>],
    current_key: Option<&K>,
    direction: SpatialDirection,
) -> Option<&'a K> {
    let Some(cur) = current_key else {
        return candidates.iter().find(|c| !c.disabled).map(|c| &c.key);
    };
    let Some(origin) = candidates.iter().find(|c| &c.key == cur) else {
        return candidates.iter().find(|c| !c.disabled).map(|c| &c.key);
    };
    nearest_in_direction(origin.rect, candidates, direction, Some(cur))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_aligned_in_cone_neighbor_over_closer_diagonal() {
        let origin = SpatialRect::new(0.0, 0.0, 40.0, 40.0);
        let candidates = vec![
            SpatialCandidate::new("aligned", SpatialRect::new(60.0, 0.0, 40.0, 40.0)),
            SpatialCandidate::new("diagonal", SpatialRect::new(45.0, 50.0, 40.0, 40.0)),
        ];
        assert_eq!(
            nearest_in_direction(origin, &candidates, SpatialDirection::Right, None),
            Some(&"aligned")
        );
    }

    #[test]
    fn skips_disabled_candidates_and_supports_all_four_directions() {
        let candidates = vec![
            SpatialCandidate::new("tl", SpatialRect::new(0.0, 0.0, 40.0, 40.0)),
            SpatialCandidate::new("tr", SpatialRect::new(60.0, 0.0, 40.0, 40.0)).disabled(true),
            SpatialCandidate::new("tr2", SpatialRect::new(120.0, 0.0, 40.0, 40.0)),
            SpatialCandidate::new("bl", SpatialRect::new(0.0, 60.0, 40.0, 40.0)),
        ];
        assert_eq!(
            spatial_move(&candidates, Some(&"tl"), SpatialDirection::Right),
            Some(&"tr2")
        );
        assert_eq!(
            spatial_move(&candidates, Some(&"tl"), SpatialDirection::Down),
            Some(&"bl")
        );
        assert_eq!(
            spatial_move(&candidates, Some(&"bl"), SpatialDirection::Up),
            Some(&"tl")
        );
        assert_eq!(
            spatial_move(&candidates, Some(&"tr2"), SpatialDirection::Left),
            Some(&"tl")
        );
    }
}
