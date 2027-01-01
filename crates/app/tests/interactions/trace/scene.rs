//! Compare semantic markers by identity. A missing selector is a visibility change.

use super::super::catalog::{Contract, Motion, Region};
use super::Defect;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) type Scene = Vec<Marker>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Marker {
    pub(crate) selector: String,
    pub(crate) region: Region,
    pub(crate) bounds: Bounds,
    pub(crate) fingerprint: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Bounds {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone, Copy)]
pub(super) enum DividerTarget {
    Pointer,
    Snap,
    Limit,
    Balance,
}

impl DividerTarget {
    fn reached(self, before: Bounds, after: Bounds, point: [i32; 2], baseline: &View<'_>) -> bool {
        if before.width != after.width || before.height != after.height {
            return false;
        }

        let axis = match (before.x != after.x, before.y != after.y) {
            (true, false) => Axis::X,
            (false, true) => Axis::Y,
            _ => return false,
        };

        match self {
            Self::Pointer => after.contains(point),
            Self::Limit => {
                let cursor = i64::from(match axis {
                    Axis::X => point[0],
                    Axis::Y => point[1],
                });
                let (start, length) = after.span(axis);
                if start < before.span(axis).0 {
                    cursor < start
                } else {
                    cursor >= start + length
                }
            }
            Self::Snap | Self::Balance => {
                if matches!(self, Self::Balance) && !before.contains(point) {
                    return false;
                }
                let Some(grid) = baseline.split_grid() else {
                    return false;
                };

                let center = |bounds: Bounds| {
                    let (start, length) = bounds.span(axis);
                    2 * start + length
                };
                center(after).abs_diff(center(grid)) <= 1
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

impl Bounds {
    fn span(self, axis: Axis) -> (i64, i64) {
        match axis {
            Axis::X => (i64::from(self.x), i64::from(self.width)),
            Axis::Y => (i64::from(self.y), i64::from(self.height)),
        }
    }

    fn contains(self, [x, y]: [i32; 2]) -> bool {
        let dx = i64::from(x) - i64::from(self.x);
        let dy = i64::from(y) - i64::from(self.y);
        (0..i64::from(self.width)).contains(&dx) && (0..i64::from(self.height)).contains(&dy)
    }
}

pub(super) struct View<'scene>(BTreeMap<&'scene str, &'scene Marker>);

impl<'scene> View<'scene> {
    pub(super) fn try_new(scene: &'scene [Marker]) -> Result<Self, Defect> {
        if scene.is_empty() {
            return Err(Defect::Blank);
        }

        let mut markers = BTreeMap::new();
        for marker in scene {
            let id = marker.selector.as_str();
            if id.is_empty() || marker.bounds.width == 0 || marker.bounds.height == 0 {
                return Err(Defect::Missing(id.into()));
            }
            if markers.insert(id, marker).is_some() {
                return Err(Defect::Duplicate(id.into()));
            }
        }

        Ok(Self(markers))
    }

    pub(super) fn changed(&self, other: &Self, region: Region) -> bool {
        self.markers(region).ne(other.markers(region))
    }

    pub(super) fn moved_divider_to(
        &self,
        current: &Self,
        point: [i32; 2],
        target: DividerTarget,
    ) -> bool {
        self.markers(Region::Divider).any(|marker| {
            let Some(moved) = current.0.get(marker.selector.as_str()) else {
                return false;
            };
            moved.region == Region::Divider
                && target.reached(marker.bounds, moved.bounds, point, self)
        })
    }

    fn split_grid(&self) -> Option<Bounds> {
        let mut grids = self.markers(Region::Grid);
        let grid = grids.next()?;
        grids.next().is_none().then_some(grid.bounds)
    }

    pub(super) fn content_changed(&self, other: &Self, region: Region) -> bool {
        self.content(region).ne(other.content(region))
    }

    pub(super) fn allows(&self, other: &Self, contract: Contract) -> bool {
        for &region in contract.fixed {
            if !self.0.values().any(|marker| marker.region == region)
                || !self.same_geometry(other, region)
            {
                return false;
            }
        }

        contract.motion != Motion::Stationary
            || self.0.iter().all(|(id, marker)| {
                other
                    .0
                    .get(id)
                    .is_none_or(|next| next.bounds == marker.bounds)
            })
    }

    pub(super) fn same_geometry(&self, other: &Self, region: Region) -> bool {
        self.geometry(region).eq(other.geometry(region))
    }

    fn markers(&self, region: Region) -> impl Iterator<Item = &Marker> {
        self.0
            .values()
            .copied()
            .filter(move |marker| marker.region == region)
    }

    fn content(&self, region: Region) -> impl Iterator<Item = (&str, u64)> {
        self.markers(region)
            .map(|marker| (marker.selector.as_str(), marker.fingerprint))
    }

    fn geometry(&self, region: Region) -> impl Iterator<Item = (&str, Bounds)> {
        self.markers(region)
            .map(|marker| (marker.selector.as_str(), marker.bounds))
    }

    pub(super) fn compare(&self, actual: &Self) -> Result<(), Defect> {
        for (&id, &expected) in &self.0 {
            let Some(&seen) = actual.0.get(id) else {
                return Err(Defect::Missing(id.into()));
            };
            if seen.bounds != expected.bounds {
                return Err(Defect::Shifted(id.into()));
            }
            if seen.region != expected.region || seen.fingerprint != expected.fingerprint {
                return Err(Defect::Stale(id.into()));
            }
        }

        if let Some(id) = actual.0.keys().find(|id| !self.0.contains_key(**id)) {
            return Err(Defect::Unexpected((*id).into()));
        }

        Ok(())
    }
}
