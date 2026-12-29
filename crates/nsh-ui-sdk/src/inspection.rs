//! Read-only selection for a frozen row or column of sibling frames.
//!
//! Feed this the complete, ordered layout of one visible strip, in logical
//! points relative to its viewport. A host can render the returned spans as
//! focusable choices on an inert copy. There is no registry lookup, text
//! extraction, action dispatch or platform event interception here.

use std::ops::Range;

/// Indices in the supplied frame list, valid only for this observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Item(usize),
    Gap { before: usize, after: usize },
}

/// One visible choice. Keep the full extent for measurements and use only
/// the clipped extent for hit testing or drawing the selection highlight.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub subject: Subject,
    pub full: Range<f32>,
    pub visible: Range<f32>,
}

impl Span {
    /// Position in the original item, even when scrolled partly off screen.
    pub fn offset(&self, point: f32) -> Option<f32> {
        self.visible
            .contains(&point)
            .then_some(point - self.full.start)
    }
}

/// Return choices in visual order, suitable for pointer and keyboard navigation.
/// Gaps require two visible neighbors. Pass all frames, including off-screen
/// siblings. Invalid, overlapping or unsorted input returns `None` rather than
/// inferring a relationship across an unknown region. For overlapping panes,
/// occlusion or transforms, resolve visibility in the native host first.
pub fn inspect_strip(viewport: f32, frames: &[Range<f32>]) -> Option<Vec<Span>> {
    if !viewport.is_finite() || viewport <= 0.0 {
        return None;
    }
    let mut choices = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        if !((frame.end - frame.start).is_finite() && frame.start < frame.end)
            || (index > 0 && frame.start < frames[index - 1].end)
        {
            return None;
        }
        let visible = frame.start.max(0.0)..frame.end.min(viewport);
        if visible.is_empty() {
            continue;
        }
        if index > 0 {
            let before = index - 1;
            let start = frames[before].end;
            if start > 0.0 && start < frame.start {
                choices.push(Span {
                    subject: Subject::Gap {
                        before,
                        after: index,
                    },
                    full: start..frame.start,
                    visible: start..frame.start,
                });
            }
        }
        choices.push(Span {
            subject: Subject::Item(index),
            full: frame.clone(),
            visible,
        });
    }
    Some(choices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_input_methods_share_one_order_and_half_open_edges() {
        let Some(spans) = inspect_strip(80., &[-50.0..-30., -20.0..30., 34.5..60., 60.0..100.])
        else {
            panic!("valid sibling layout")
        };
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0].subject, Subject::Item(1));
        assert_eq!(spans[0].offset(0.), Some(20.));
        assert_eq!(spans[0].offset(-1.), None);
        assert_eq!(spans[0].offset(30.), None);
        assert_eq!(
            spans[1].subject,
            Subject::Gap {
                before: 1,
                after: 2
            }
        );
        assert_eq!(spans[1].offset(30.), Some(0.));
        assert_eq!(spans[1].offset(34.5), None);
        assert_eq!(spans[2].offset(34.5), Some(0.));
        assert_eq!(spans[3].visible, 60.0..80.);
        assert_eq!(spans[3].offset(80.), None);
    }

    #[test]
    fn never_infer_an_unseen_neighbor_or_guess_through_overlap() {
        assert_eq!(inspect_strip(20., &[-5.0..0., 20.0..50.]), Some(vec![]));
        assert!(inspect_strip(20., &[0.0..5., 4.0..7.]).is_none());
        assert!(inspect_strip(20., &[0.0..5., 22.0..f32::NAN]).is_none());
        assert!(inspect_strip(f32::INFINITY, &[]).is_none());
    }
}
