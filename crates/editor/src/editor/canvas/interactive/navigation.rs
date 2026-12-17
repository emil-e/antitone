use crate::{
    Error,
    frame_raster::FrameRaster,
    rendering::preview::{DisplayFrame, ViewCompositor},
};
use std::sync::Arc;

/// Retain the navigation composite independently of whichever image can cover the viewport now.
#[derive(Default)]
pub(super) struct Navigation {
    previous: Option<Arc<DisplayFrame>>,
    #[cfg(test)]
    held_candidate: bool,
}

impl Navigation {
    #[cfg(test)]
    pub(super) fn hold_candidate(&mut self, held: bool) {
        self.held_candidate = held;
    }

    pub(super) fn present(
        &mut self,
        compositor: Option<&ViewCompositor>,
        detail: &Arc<DisplayFrame>,
        underlay: Option<&Arc<DisplayFrame>>,
        frame: FrameRaster,
    ) -> Result<Arc<DisplayFrame>, Error> {
        #[cfg(test)]
        if self.held_candidate {
            let candidate = self
                .previous
                .clone()
                .expect("fixture has presented a composite");
            return Ok(Self::cover(candidate, underlay, frame));
        }
        let candidate = match (underlay, compositor) {
            (Some(underlay), Some(compositor)) => compositor.composite(
                detail.clone(),
                underlay.clone(),
                frame,
                self.previous.as_ref(),
            )?,
            _ => detail.clone(),
        };
        if candidate.is_composite() {
            self.previous = Some(candidate.clone());
        } else if !self.previous.as_ref().is_some_and(|old| old.in_flight()) {
            self.previous = None;
        }

        Ok(Self::cover(candidate, underlay, frame))
    }

    fn cover(
        candidate: Arc<DisplayFrame>,
        underlay: Option<&Arc<DisplayFrame>>,
        frame: FrameRaster,
    ) -> Arc<DisplayFrame> {
        let covers = |view: &DisplayFrame| {
            let raster = view.frame();
            raster.composition == frame.composition
                && (0..2)
                    .all(|i| raster.min.0[i] <= frame.min.0[i] && raster.max.0[i] >= frame.max.0[i])
        };
        // An in-flight composite can predate the current grade even when it still
        // covers the viewport. Never switch back to that grade during a pan.
        if let Some(underlay) = underlay.filter(|underlay| covers(underlay))
            && (!covers(&candidate)
                || !candidate.matches_photograph(underlay.capture())
                || candidate.target() != underlay.target())
        {
            return underlay.clone();
        }
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use antitone::{
        evaluation::Context,
        geometry::{Composition, FramePoint},
        gpu,
        photographic::{parameters::ProcessingParameters, stages::look::Looks},
        rendering::{
            OutputTarget,
            preview::{PhotographRequest, PreviewRenderer},
        },
        scan::DevelopedSource,
    };

    #[test]
    fn detail_only_frame_releases_the_completed_navigation_composite() {
        pollster::block_on(async {
            let instance = gpu::instance();
            let adapter = instance.request_adapter(&Default::default()).await.unwrap();
            let (device, queue) = gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
            let source = Arc::new(
                DevelopedSource::open(
                    &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../tests/fixtures/raw/patches.dng"),
                    None,
                )
                .unwrap(),
            );
            let composition =
                Composition::new(source.area(), Default::default(), Default::default()).unwrap();
            let full = FrameRaster::full(composition).unwrap();
            let detail_area = FrameRaster::new(
                composition,
                full.min,
                FramePoint(full.max.0.map(|axis| axis / 2.)),
                [32, 24],
            )
            .unwrap();
            let context = Context::new(&device, Default::default());
            let looks = Arc::new(Looks::new(&device));
            let renderer = PreviewRenderer::new(context.clone(), queue.clone(), looks.clone());
            let compositor = ViewCompositor::new(&device).await.unwrap();
            let capture = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
            let request = renderer
                .working_view(&source, &capture, detail_area, OutputTarget::Srgb, [64, 48])
                .await
                .unwrap();
            request.produce(|| false).await.unwrap().unwrap();
            let frames = request.ready().unwrap();
            let detail = frames.detail.display().unwrap();
            let underlay = frames.underlay.unwrap().display().unwrap();
            let mut navigation = Navigation::default();
            let fallback = navigation
                .present(None, &detail, Some(&underlay), full)
                .unwrap();
            assert!(Arc::ptr_eq(&fallback, &underlay));
            let previous = navigation
                .present(Some(&compositor), &detail, Some(&underlay), full)
                .unwrap();
            assert!(renderer.finish_frame(&previous, &|| false).unwrap());
            let previous_owner = Arc::downgrade(&previous);
            drop(previous);
            assert!(previous_owner.upgrade().is_some());

            let visible = navigation
                .present(Some(&compositor), &detail, None, detail_area)
                .unwrap();
            assert!(Arc::ptr_eq(&visible, &detail));
            assert!(previous_owner.upgrade().is_none());
        });
    }
}
