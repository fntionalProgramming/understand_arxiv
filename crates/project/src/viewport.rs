//! The viewport transform, without any drawing: `screen = (doc − offset) × scale`.

/// The zoom levels of the zoom keys.
pub const STEPS: [f32; 12] = [0.5, 0.67, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 3., 4.];

/// Nothing can be zoomed in further than this.
pub(crate) const MOST_SCALE: f32 = 4.;

/// Keeps a scale between 25 and 400 %, for reading.
pub fn clamp_scale(scale: f32) -> f32 {
    scale.clamp(0.25, MOST_SCALE)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// The new scale after a zoom key. It stays the same if there's no step in that direction.
pub fn zoom(scale: f32, zoom: Zoom) -> f32 {
    // A level that looks like a step, because it's shown as a whole percentage, counts as one.
    let same = 0.005;
    let step = match zoom {
        Zoom::In => STEPS.into_iter().find(|step| *step > scale + same),
        Zoom::Out => STEPS.into_iter().rfind(|step| *step < scale - same),
        Zoom::Reset => Some(1.),
    };
    step.unwrap_or(scale)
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

    /// Keeps the gap on each side of the content (in document space) at most as wide as at
    /// 100 %, when it's centred in the view (in screen space). Zooming in from there only makes
    /// the gaps smaller, so this never moves a point that has to stay put. Up to 100 %, content
    /// that fits is centred. Both spaces start in the middle.
    pub fn clamped(self, content: f32, view: f32) -> Self {
        let most = ((content - view.min(content) / self.scale) / 2.).max(0.);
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
            scale = zoom(scale, Zoom::In);
            assert_eq!(scale, expected);
        }
        // From between two steps, they go to the next one.
        assert_eq!((zoom(1.37, Zoom::In), zoom(1.37, Zoom::Out)), (1.5, 1.25));
        assert_eq!((zoom(0.3, Zoom::In), zoom(0.3, Zoom::Out)), (0.5, 0.3));
        assert_eq!((zoom(4., Zoom::In), zoom(0.5, Zoom::Out)), (4., 0.5));
        assert_eq!(zoom(1.37, Zoom::Reset), 1.);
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

        // At 250 %, 680 is 1700 wide. In an 800 wide view, each gap can be 60, as at 100 %.
        let far = Axis {
            offset: 999.,
            ..zoomed
        };
        assert_eq!(far.clamped(680., 800.).to_screen(0.), -510.);
        // A narrower view has no gaps at 100 %.
        assert_eq!(far.clamped(680., 500.).to_screen(0.), -600.);
        for scale in [0.5, 1.] {
            assert_eq!(Axis { scale, ..far }.clamped(680., 800.).offset, 0.);
        }
    }
}
