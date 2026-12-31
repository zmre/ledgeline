//! Value axes: round ("nice") tick steps and the linear map from values to
//! pixels. Pixels only: nothing here decides anything about the data, so
//! `f64` is the right type (the exact `Dec` values are kept for labels).

/// A value axis' ticks.
#[derive(Debug, Clone, PartialEq)]
pub struct Ticks {
    /// The axis' low end (a multiple of `step`).
    pub min: f64,
    /// The axis' high end (a multiple of `step`).
    pub max: f64,
    /// The distance between ticks.
    pub step: f64,
    /// The tick values, low to high.
    pub values: Vec<f64>,
}

/// The round step nearest above `raw`: 1, 2, 2.5 or 5 times a power of ten.
#[must_use]
pub fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    let fraction = raw / magnitude;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 2.5 {
        2.5
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * magnitude
}

/// Ticks covering `[lo, hi]` in about `target` steps. An empty range is
/// widened around its one value (to `0..1` when that value is zero).
#[must_use]
pub fn ticks(lo: f64, hi: f64, target: usize) -> Ticks {
    let (lo, hi) = if lo.is_finite() && hi.is_finite() {
        (lo.min(hi), lo.max(hi))
    } else {
        (0.0, 1.0)
    };
    let (lo, hi) = if (hi - lo).abs() < f64::EPSILON {
        if lo == 0.0 {
            (0.0, 1.0)
        } else {
            let pad = lo.abs() * 0.1;
            (lo - pad, hi + pad)
        }
    } else {
        (lo, hi)
    };
    let step = nice_step((hi - lo) / target.max(1) as f64);
    // The epsilon forgives float noise toward the data (0.30000000000000004
    // ÷ 0.1 is not quite 3), never adding a tick past it.
    let first = (lo / step + 1e-9).floor();
    let last = (hi / step - 1e-9).ceil();
    // Bounded: (hi - lo) / step is at most about `target` × 2.5.
    #[allow(clippy::cast_possible_truncation)]
    let (first_k, last_k) = (first as i64, last as i64);
    let values = (first_k..=last_k).map(|k| k as f64 * step).collect();
    Ticks {
        min: first * step,
        max: last * step,
        step,
        values,
    }
}

/// How many decimals a tick step needs (`2.5` → 1, `0.25` → 2, `500` → 0).
#[must_use]
pub fn decimals_for(step: f64) -> usize {
    (0..6)
        .find(|&d| {
            let scaled = step * 10f64.powi(i32::try_from(d).unwrap_or(0));
            (scaled - scaled.round()).abs() < 1e-6
        })
        .unwrap_or(6)
}

/// [`decimals_for`], for a number format.
#[must_use]
pub fn axis_places(step: f64) -> u32 {
    u32::try_from(decimals_for(step)).unwrap_or(0)
}

/// A linear map from a domain `[d0, d1]` to a range `[r0, r1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Linear {
    d0: f64,
    d1: f64,
    r0: f64,
    r1: f64,
}

impl Linear {
    /// The map from `domain` to `range`.
    #[must_use]
    pub fn new(domain: (f64, f64), range: (f64, f64)) -> Self {
        Self {
            d0: domain.0,
            d1: domain.1,
            r0: range.0,
            r1: range.1,
        }
    }

    /// Where `value` lands.
    #[must_use]
    pub fn at(&self, value: f64) -> f64 {
        let span = self.d1 - self.d0;
        if span.abs() < f64::EPSILON {
            return f64::midpoint(self.r0, self.r1);
        }
        self.r0 + (value - self.d0) / span * (self.r1 - self.r0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_round() {
        assert_eq!(nice_step(0.7), 1.0);
        assert_eq!(nice_step(1.3), 2.0);
        assert_eq!(nice_step(2.2), 2.5);
        assert_eq!(nice_step(3.0), 5.0);
        assert_eq!(nice_step(7.0), 10.0);
        assert_eq!(nice_step(260.0), 500.0);
        assert_eq!(nice_step(0.0), 1.0);
    }

    #[test]
    fn ticks_cover_the_range() {
        let t = ticks(0.0, 1200.0, 4);
        assert_eq!(t.min, 0.0);
        assert!(t.max >= 1200.0);
        assert_eq!(t.values.first(), Some(&0.0), "no tick below the data");
        let t = ticks(0.0, 21.1, 5);
        assert_eq!((t.min, t.max), (0.0, 25.0));
        assert_eq!(t.values.first(), Some(&0.0));
        let t = ticks(-35.0, 80.0, 5);
        assert!(t.min <= -35.0 && t.max >= 80.0);
        assert!(t.values.contains(&0.0));
        let flat = ticks(5.0, 5.0, 4);
        assert!(flat.min < 5.0 && flat.max > 5.0);
        let zero = ticks(0.0, 0.0, 4);
        assert_eq!((zero.min, zero.max), (0.0, 1.0));
    }

    #[test]
    fn decimals_follow_the_step() {
        assert_eq!(decimals_for(500.0), 0);
        assert_eq!(decimals_for(2.5), 1);
        assert_eq!(decimals_for(0.25), 2);
    }

    #[test]
    fn linear_maps_and_flips() {
        let y = Linear::new((0.0, 100.0), (200.0, 0.0));
        assert_eq!(y.at(0.0), 200.0);
        assert_eq!(y.at(100.0), 0.0);
        assert_eq!(y.at(50.0), 100.0);
        assert_eq!(Linear::new((3.0, 3.0), (0.0, 10.0)).at(3.0), 5.0);
    }
}
