//! Initial display grouping and full recomputation of a moved segment boundary.

use crate::context::{Degraded, Limits, Workspace};
use crate::context_model::{Model, BOUNDARY};

/// A functional word or suffix that attaches to the previous display segment.
pub const ATTACH_LEFT: u16 = 1;

/// Editing segment with byte boundaries and scoring context at each edge.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// Start byte in the original reading.
    pub start: usize,
    /// Exclusive end byte in the original reading.
    pub end: usize,
    /// Left context of the first lexical node.
    pub left: u16,
    /// Right context of the last lexical node.
    pub right: u16,
    /// A fixed segment cannot be resized by its neighbor.
    pub locked: bool,
}

/// Move the boundary by one UTF-8 scalar.
#[derive(Clone, Copy)]
pub enum Resize {
    /// Transfer the first scalar of the right segment to the left.
    Expand,
    /// Transfer the last scalar of the left segment to the right.
    Shrink,
}

/// Group the best lexical path into display segments. Empty lexically
/// unconverted spans of the same run stay adjacent.
pub fn group(
    ws: &Workspace<'_>,
    steps: usize,
    model: Model<'_>,
    reading: &str,
    out: &mut [Segment],
) -> Result<usize, Degraded> {
    let mut length = 0;
    let mut previous_raw = false;
    let mut start = 0;
    for i in 0..steps {
        let node = ws.piece(i, model, reading).ok_or(Degraded::Unreachable)?;
        if node.start != start {
            return Err(Degraded::Input);
        }
        start = node.end;
        let raw = node.stable_id.is_none();
        if length > 0 && (node.flags & ATTACH_LEFT != 0 || (raw && previous_raw)) {
            let old: &mut Segment = &mut out[length - 1];
            old.end = node.end;
            old.right = node.right;
        } else {
            *out.get_mut(length).ok_or(Degraded::Result)? = Segment {
                start: node.start,
                end: node.end,
                left: node.left,
                right: node.right,
                locked: false,
            };
            length += 1;
        }
        previous_raw = raw;
    }
    if start != reading.len() {
        return Err(Degraded::Input);
    }
    Ok(length)
}

/// Recompute the two changed segments using the neighboring contexts. On
/// failure the segment list is unchanged. On success the workspace holds the
/// pair's best path, with offsets relative to that pair.
pub fn resize(
    ws: &mut Workspace<'_>,
    model: Model<'_>,
    reading: &str,
    segments: &mut [Segment],
    left_index: usize,
    direction: Resize,
    limits: Limits,
) -> Result<usize, Degraded> {
    let right_index = left_index.checked_add(1).ok_or(Degraded::Input)?;
    let left = *segments.get(left_index).ok_or(Degraded::Input)?;
    let right = *segments.get(right_index).ok_or(Degraded::Input)?;
    if left.locked
        || right.locked
        || left.end != right.start
        || left.start >= left.end
        || right.start >= right.end
    {
        return Err(Degraded::Input);
    }
    let pair = reading.get(left.start..right.end).ok_or(Degraded::Input)?;
    let old_boundary = left.end - left.start;
    let new_boundary = match direction {
        Resize::Expand => {
            old_boundary
                + pair
                    .get(old_boundary..)
                    .and_then(|s| s.chars().next())
                    .ok_or(Degraded::Input)?
                    .len_utf8()
        }
        Resize::Shrink => {
            pair.get(..old_boundary)
                .and_then(|s| s.char_indices().next_back())
                .ok_or(Degraded::Input)?
                .0
        }
    };
    let previous = left_index
        .checked_sub(1)
        .and_then(|i| segments.get(i))
        .map_or(BOUNDARY, |s| s.right);
    let next = right_index
        .checked_add(1)
        .and_then(|i| segments.get(i))
        .map_or(BOUNDARY, |s| s.left);
    let result = ws.convert_at(model, pair, limits, previous, next, new_boundary);
    result.cost?;
    let mut parts = [None, None];
    for i in 0..result.steps {
        let node = ws.piece(i, model, pair).ok_or(Degraded::Unreachable)?;
        let index = usize::from(node.start >= new_boundary);
        let part = parts[index].get_or_insert(Segment {
            start: left.start + node.start,
            end: 0,
            left: node.left,
            right: node.right,
            locked: false,
        });
        part.end = left.start + node.end;
        part.right = node.right;
    }
    let [Some(new_left), Some(new_right)] = parts else {
        return Err(Degraded::Unreachable);
    };
    segments[left_index] = new_left;
    segments[right_index] = new_right;
    Ok(new_left.end)
}
