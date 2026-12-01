//! The viewport transform, without any drawing: `screen = (doc − offset) × scale`.

/// The zoom levels of the zoom keys.
pub const STEPS: [f32; 12] = [0.5, 0.67, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 3., 4.];

/// Keeps a scale between 25 and 400 %.
pub fn clamp_scale(scale: f32) -> f32 {
    scale.clamp(0.25, 4.)
}

/// The next zoom level for the zoom keys, if there is one.
pub fn next_step(scale: f32, zoom_in: bool) -> Option<f32> {
    // A level that looks like a step, because it's shown as a whole percentage, counts as one.
    let same = 0.005;
    if zoom_in {
        STEPS.into_iter().find(|step| *step > scale + same)
    } else {
        STEPS.into_iter().rfind(|step| *step < scale - same)
    }
}

/// The transform along one axis. Where each space starts is up to the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// In document space.
    pub offset: f32,
    pub scale: f32,
}

impl Axis {
    pub fn to_screen(self, doc: f32) -> f32 {
        (doc - self.offset) * self.scale
    }

    pub fn to_doc(self, screen: f32) -> f32 {
        screen / self.scale + self.offset
    }

    /// Changes the scale. What's at `screen` stays there.
    pub fn zoomed(self, scale: f32, screen: f32) -> Self {
        let offset = self.to_doc(screen) - screen / scale;
        Self { offset, scale }
    }

    /// Doesn't let the view (in screen space) go past the edges of the content (in document
    /// space). Content that fits is centred. Both spaces start in the middle.
    pub fn clamped(self, content: f32, view: f32) -> Self {
        let most = ((content - view / self.scale) / 2.).max(0.);
        let offset = self.offset.clamp(-most, most);
        Self { offset, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keys_go_through_the_steps_and_scales_are_clamped() {
        let mut scale = 1.;
        for expected in [1.1, 1.25, 1.5] {
            scale = next_step(scale, true).unwrap();
            assert_eq!(scale, expected);
        }
        // From between two steps, they go to the next one.
        assert_eq!(next_step(1.37, true), Some(1.5));
        assert_eq!(next_step(1.37, false), Some(1.25));
        assert_eq!(next_step(0.3, true), Some(0.5));
        assert_eq!(next_step(0.3, false), None);
        assert_eq!((next_step(0.5, false), next_step(4., true)), (None, None));
        assert_eq!((clamp_scale(0.1), clamp_scale(9.)), (0.25, 4.));
    }

    #[test]
    fn zooming_keeps_a_point_and_the_view_stays_on_the_content() {
        let axis = Axis {
            offset: 30.,
            scale: 1.,
        };
        let doc = axis.to_doc(120.);
        let zoomed = axis.zoomed(2.5, 120.);
        assert!((zoomed.to_screen(doc) - 120.).abs() < 0.01);

        // At 250 %, 680 is 1700 wide, so an 800 wide view can be 450 from the middle.
        let far = Axis {
            offset: 999.,
            ..zoomed
        };
        assert_eq!(far.clamped(680., 800.).to_screen(0.), -450.);
        assert_eq!(far.clamped(680., 1800.).offset, 0.);
    }
}
