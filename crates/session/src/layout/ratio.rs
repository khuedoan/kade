use super::SplitPlacement;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::str::FromStr;

const MIN_PERCENT: u8 = 1;
const MAX_PERCENT: u8 = 99;

fn checked_percent(percent: u8) -> Result<u8, &'static str> {
    if (MIN_PERCENT..=MAX_PERCENT).contains(&percent) {
        Ok(percent)
    } else {
        Err("Split percentage must be 1 to 99")
    }
}

/// The whole percentage assigned to a new, moved, or focused pane.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema), schemars(extend("minimum" = MIN_PERCENT, "maximum" = MAX_PERCENT)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(into = "u8")]
pub struct PanePercent(u8);

impl PanePercent {
    /// JSON field rule for the type and range of a split percentage.
    pub const INPUT_ERROR: &'static str = "Set `percent` to a whole number from 1 through 99";

    /// Give the two children equal shares.
    pub const HALF: Self = Self(50);

    /// Return the whole percentage for display or transport.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Convert the pane's share to the first child's share in layout order.
    #[must_use]
    pub const fn first_child(self, placement: SplitPlacement) -> SplitRatio {
        let percent = match placement {
            SplitPlacement::Before(_) => self.0,
            SplitPlacement::After(_) => 100 - self.0,
        };
        SplitRatio::whole_percent(percent)
    }
}

impl<'de> Deserialize<'de> for PanePercent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let percent =
            u8::deserialize(deserializer).map_err(|_| de::Error::custom(Self::INPUT_ERROR))?;
        Self::try_from(percent).map_err(|_| de::Error::custom(Self::INPUT_ERROR))
    }
}

impl TryFrom<u8> for PanePercent {
    type Error = &'static str;

    fn try_from(percent: u8) -> Result<Self, Self::Error> {
        checked_percent(percent).map(Self)
    }
}

impl From<PanePercent> for u8 {
    fn from(percent: PanePercent) -> Self {
        percent.get()
    }
}

impl FromStr for PanePercent {
    type Err = &'static str;

    fn from_str(percent: &str) -> Result<Self, Self::Err> {
        let percent = percent
            .parse::<u8>()
            .map_err(|_| "Expected a whole percentage")?;
        Self::try_from(percent)
    }
}

/// The first child's share. Use fixed-point arithmetic for identical pixel bounds on every client.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema), schemars(extend("minimum" = SplitRatio::MIN_FRACTION, "maximum" = SplitRatio::MAX_FRACTION)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct SplitRatio(u32);

impl SplitRatio {
    /// Validation rule for a split outside the supported range.
    pub const RANGE_ERROR: &'static str = "Split ratio must be between 0.01 and 0.99";

    const SCALE: u32 = 1_000_000;
    const POINT: u32 = Self::SCALE / 100;
    const MIN_FRACTION: f64 = MIN_PERCENT as f64 / 100.;
    const MAX_FRACTION: f64 = MAX_PERCENT as f64 / 100.;
    const INTERACTIVE_MIN: u32 = 10 * Self::POINT;
    const INTERACTIVE_MAX: u32 = 90 * Self::POINT;

    /// Two equal children.
    pub const HALF: Self = Self(Self::SCALE / 2);

    /// Convert the first child's whole percentage.
    ///
    /// # Errors
    /// Reject percentages outside 1 through 99.
    pub fn from_percent(percent: u8) -> Result<Self, &'static str> {
        checked_percent(percent).map(Self::whole_percent)
    }

    const fn whole_percent(percent: u8) -> Self {
        Self(percent as u32 * Self::POINT)
    }

    /// Round up because drawing rounds the shared boundary down.
    #[must_use]
    pub fn at(offset: i32, span: i32) -> Self {
        if offset == span / 2 || span <= 1 {
            return Self::HALF;
        }
        let units = Self::rounded_units(offset.clamp(0, span).unsigned_abs(), span.unsigned_abs());
        Self(units.clamp(
            u32::from(MIN_PERCENT) * Self::POINT,
            u32::from(MAX_PERCENT) * Self::POINT,
        ))
    }

    fn rounded_units(part: u32, total: u32) -> u32 {
        let scaled = (u64::from(part) * u64::from(Self::SCALE)).div_ceil(u64::from(total));
        u32::try_from(scaled).expect("a fraction is at most one")
    }

    pub(super) fn balanced(part: u32, total: u32) -> Self {
        Self(Self::rounded_units(part, total).clamp(Self::INTERACTIVE_MIN, Self::INTERACTIVE_MAX))
    }

    pub(super) fn exact_balance(part: u32, total: u32) -> bool {
        let scaled = u64::from(part) * u64::from(Self::SCALE);
        let total = u64::from(total);
        (total * u64::from(Self::INTERACTIVE_MIN)..=total * u64::from(Self::INTERACTIVE_MAX))
            .contains(&scaled)
    }

    /// Round to whole percentage points for display.
    #[must_use]
    pub const fn percent(self) -> u32 {
        (self.0 + Self::POINT / 2) / Self::POINT
    }

    pub(super) fn adjusted(self, delta: i16) -> Self {
        Self(
            self.0
                .saturating_add_signed(i32::from(delta) * Self::POINT.cast_signed())
                .clamp(
                    self.0.min(Self::INTERACTIVE_MIN),
                    self.0.max(Self::INTERACTIVE_MAX),
                ),
        )
    }

    pub(super) const fn parts(self) -> (u32, u32) {
        (self.0, Self::SCALE)
    }
}

impl From<SplitRatio> for f64 {
    fn from(value: SplitRatio) -> Self {
        Self::from(value.0) / Self::from(SplitRatio::SCALE)
    }
}

impl TryFrom<f64> for SplitRatio {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if !(Self::MIN_FRACTION..=Self::MAX_FRACTION).contains(&value) {
            return Err(Self::RANGE_ERROR);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "The bound excludes negative, non-finite and oversized values"
        )]
        Ok(Self((value * f64::from(Self::SCALE)).round() as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SplitAxis;

    #[test]
    fn invalid_shares_have_no_ratio() {
        for invalid in [0, 100, u8::MAX] {
            PanePercent::try_from(invalid).unwrap_err();
            SplitRatio::from_percent(invalid).unwrap_err();
        }
        for invalid in [f64::NAN, f64::INFINITY, -0.01, 0., 0.009_999, 0.990_001, 1.] {
            SplitRatio::try_from(invalid).unwrap_err();
        }
    }

    #[test]
    fn pane_percent_maps_to_either_child() {
        for percent in 1..=99 {
            let pane = PanePercent::try_from(percent).unwrap();
            assert_eq!(
                Ok(pane.first_child(SplitPlacement::Before(SplitAxis::Horizontal))),
                SplitRatio::from_percent(percent)
            );
            assert_eq!(
                Ok(pane.first_child(SplitPlacement::After(SplitAxis::Vertical))),
                SplitRatio::from_percent(100 - percent)
            );
        }
    }

    #[test]
    fn relative_resize_respects_an_existing_explicit_limit() {
        let small = SplitRatio::from_percent(1).unwrap();
        let large = SplitRatio::from_percent(99).unwrap();
        assert_eq!(small.adjusted(-5), small);
        assert_eq!(large.adjusted(5), large);
        assert_eq!(small.adjusted(5).percent(), 6);
        assert_eq!(large.adjusted(-5).percent(), 94);
        assert_eq!(SplitRatio::HALF.adjusted(-50).percent(), 10);
        assert_eq!(SplitRatio::HALF.adjusted(50).percent(), 90);
    }
}
