use super::*;
use std::pin::Pin;

pub(in crate::editor) type Work<I, T> =
    Box<dyn FnOnce(I, Cancellation) -> Pin<Box<dyn Future<Output = Result<Option<T>, String>>>>>;

#[derive(Default)]
pub(in crate::editor) struct Workers {
    pub preparation: RefCell<Option<Work<Document, Approved>>>,
    pub fit: RefCell<Option<Work<Request, Box<Outcome>>>>,
}

pub(in crate::editor) struct Reply<I, T> {
    pub result: oneshot::Sender<Result<Option<T>, String>>,
    pub request: oneshot::Receiver<I>,
}

fn reply<I: 'static, T: 'static>() -> (Work<I, T>, Reply<I, T>) {
    let (result, receive) = oneshot::channel();
    let (capture, request) = oneshot::channel();
    let work: Work<I, T> = Box::new(move |request, _| {
        Box::pin(async move {
            let _ = capture.send(request);
            receive
                .await
                .unwrap_or_else(|_| Err("programmed analysis worker disconnected".into()))
        })
    });
    (work, Reply { result, request })
}

pub(in crate::editor) fn request<I, T>(
    app: &mut crate::application::test_support::TestApplication<'_, Editor>,
    reply: &mut Reply<I, T>,
) -> I {
    let captured = std::cell::RefCell::new(None);
    let request = std::cell::RefCell::new(&mut reply.request);
    app.run_until(super::workflow_tests::LIMIT, |_| {
        *captured.borrow_mut() = request
            .borrow_mut()
            .try_recv()
            .expect("analysis worker input channel");
        captured.borrow().is_some()
    });
    captured.into_inner().unwrap()
}

pub(in crate::editor) fn preparation(editor: &mut Editor) -> Reply<Document, Approved> {
    let (work, reply) = reply();
    *editor.document._analysis.workers.preparation.borrow_mut() = Some(work);
    reply
}

pub(in crate::editor) fn fitting(editor: &mut Editor) -> Reply<Request, Box<Outcome>> {
    let (work, reply) = reply();
    *editor.document._analysis.workers.fit.borrow_mut() = Some(work);
    reply
}

/// Declared geometry and clear plateaus from the authored RAW fixtures. Tests
/// of fitting and acceptance need not infer physical boundaries from ramps.
#[derive(Clone, Copy)]
pub(in crate::editor) enum AuthoredRebate {
    Roll,
    IlluminatedPatches,
}

impl AuthoredRebate {
    pub(in crate::editor) fn metadata(
        self,
        document: &Document,
    ) -> crate::spatial_metadata::Metadata {
        use crate::spatial_metadata::{
            Boundary, CommonSize, Metadata, Region, RollRegions, SourceRegions,
        };

        let inputs = document.spatial_inputs();
        assert_eq!(inputs.len(), document.project.sources.len());
        let mut sources = Vec::with_capacity(inputs.len());
        for input in inputs {
            let [x, y, w, h] = input.development.layout.active_area;
            let [width, height] = [w / 8, h / 8];
            let mut cells = String::new();
            for row in 0..height {
                for col in 0..width {
                    let [sx, sy] = [x + 8 * col, y + 8 * row];
                    let clear = match self {
                        Self::Roll => !(64..448).contains(&sx) || !(64..448).contains(&sy),
                        Self::IlluminatedPatches => sx < 48 && sy < 48,
                    };
                    cells.push(if clear { 'C' } else { 'A' });
                }
            }
            let [left, top, right, bottom] = match self {
                Self::Roll => [96., 96., 416., 416.],
                Self::IlluminatedPatches => [64., 64., 320., 256.],
            };
            let picture = Region {
                angle: 0.,
                skew: 0.,
                boundaries: [
                    [1., 0., left],
                    [-1., 0., -right],
                    [0., 1., top],
                    [0., -1., -bottom],
                ]
                .map(|plane| Boundary::Measured { plane }),
            };
            let mut row = document
                .spatial_metadata
                .source(input.source)
                .filter(|row| row.input == input)
                .cloned()
                .unwrap_or_else(|| SourceRegions {
                    input,
                    observation: None,
                    picture: None,
                    film: None,
                    holder_opening: None,
                    sampling: Default::default(),
                    material: None,
                });
            let mut sampling = serde_json::to_value(&row.sampling).unwrap();
            sampling["film_support"] = serde_json::json!({"size": [width, height], "cells": cells});
            row.sampling = serde_json::from_value(sampling).unwrap();
            row.picture = Some(picture);
            sources.push(row);
        }
        let metadata = Metadata {
            roll: Some(RollRegions {
                white_balance: sources[0].input.development.white_balance,
                common_size: CommonSize::fit(&sources),
                sources,
            }),
            ..Default::default()
        };
        metadata.validate().unwrap();
        metadata
    }

    pub(in crate::editor) fn install(self, editor: &mut Editor) {
        let metadata = self.metadata(&editor.document.capture());
        *editor.document.photos.spatial.store() =
            crate::spatial_metadata::Store::restored(metadata);
    }
}

pub(in crate::editor) fn reviewed(
    document: Document,
    areas: impl FnMut(SourceId) -> Areas,
) -> Request {
    let areas = authored_areas(&document, areas);
    Request { document, areas }
}

pub(in crate::editor) fn authored_areas(
    document: &Document,
    mut areas: impl FnMut(SourceId) -> Areas,
) -> Approved {
    let entries = document
        .project
        .source_ids()
        .map(|source| ReviewedPhoto {
            source,
            active: document.fixture_area(source).into(),
            areas: areas(source),
            file: document.file_key(&document.source_path(source).unwrap()),
        })
        .collect();
    Approved { entries }
}

pub(in crate::editor) struct Observation {
    pub cancelled: Cancellation,
    pub activity: Option<ActivityReporter>,
}

impl DocumentScope {
    fn active_analysis(&self) -> Option<Rc<Operation>> {
        if !self._analysis.is_active() {
            return None;
        }
        Some(
            self._analysis
                .fixture
                .borrow()
                .upgrade()?
                .borrow()
                .operation
                .clone(),
        )
    }

    pub(in crate::editor) fn analysis_viewport(&self) -> Viewport {
        let tool = self
            ._analysis
            .fixture
            .borrow()
            .upgrade()
            .expect("active review");
        let view = &tool.borrow().view;
        if view.visit.same_view(&self.view().handle()) {
            view.viewport
        } else {
            Default::default()
        }
    }

    pub(in crate::editor) fn set_analysis_zoom(&self, zoom: f32) {
        let tool = self
            ._analysis
            .fixture
            .borrow()
            .upgrade()
            .expect("active review");
        let view = &mut tool.borrow_mut().view;
        view.visit = self.view().handle();
        view.viewport.zoom = Some(zoom);
    }

    pub(in crate::editor) fn analysis_operation(&self) -> Option<Observation> {
        let operation = self.active_analysis()?;
        Some(Observation {
            cancelled: operation.cancelled.clone(),
            activity: operation.activity.borrow().clone(),
        })
    }

    pub(in crate::editor) fn analysis_review(&self) -> Option<Review> {
        self.active_analysis()?.phase.borrow().review().cloned()
    }

    pub(in crate::editor) fn edit_analysis_review(&self, edit: impl FnOnce(&mut Review)) {
        let operation = self.active_analysis().expect("active analysis");
        let mut phase = operation.phase.borrow_mut();
        let Phase::Manual { review, .. } = &mut *phase else {
            panic!("expected manual review")
        };
        edit(review);
    }

    pub(in crate::editor) fn analysis_region(&self) -> Option<Coverage> {
        self.active_analysis()?.selected_region(self.view().id()?)
    }

    pub(in crate::editor) fn set_analysis_region(&self, region: Coverage) {
        if let (Some(operation), Some(id)) = (self.active_analysis(), self.view().id()) {
            operation.edit_region(id, region).unwrap();
        }
    }
}

impl Editor {
    pub(in crate::editor) fn analysis_preparing(&self) -> bool {
        self.document
            .active_analysis()
            .is_some_and(|op| matches!(*op.phase.borrow(), Phase::Preparing))
    }

    pub(in crate::editor) fn analysis_fitting(&self) -> bool {
        self.document
            .active_analysis()
            .is_some_and(|op| op.phase.borrow().fitting())
    }

    pub(in crate::editor) fn review_areas(&self, id: SourceId) -> Option<Areas> {
        let operation = self.document.active_analysis()?;
        let phase = operation.phase.borrow();
        Some(phase.review()?.approved.entry(id)?.areas.clone())
    }

    pub(in crate::editor) fn confirm_analysis_review(&mut self, cx: &UiContext<'_, Self>) {
        assert!(self.document._analysis.is_active());
        self.dispatch_tool(tool::Action::Primary, cx);
    }

    pub(in crate::editor) fn end_analysis_review(&mut self, cx: &UiContext<'_, Self>) {
        assert!(self.document._analysis.is_active());
        self.dispatch_tool(tool::Action::Dismiss, cx);
    }

    pub(in crate::editor) fn cancel_analysis(&mut self) {
        if self.document._analysis.is_active() {
            self.hosted_action(tool::Action::Dismiss);
        }
    }

    pub(in crate::editor) fn analysis_request(&self) -> Option<Document> {
        (!self.interaction_blocked() && self.document._analysis.available().is_some())
            .then(|| self.document.capture())
    }

    pub(in crate::editor) fn begin_analysis(&mut self, cx: &UiContext<'_, Self>) {
        let Some(request) = self.analysis_request() else {
            return;
        };
        self.start_reviewed_fit(reviewed(request, |_| Areas::default()), cx);
    }

    pub(in crate::editor) fn prepare_analysis_review(
        &mut self,
        document: Document,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        let analyze = &self.document._analysis;
        let operation = analyze.operation(self.analysis_inputs(), &context, Phase::Preparing);
        let activity = operation.begin_preparation(&context).unwrap();
        let workflow = operation.clone();
        let access = context.clone();
        let notify = self.document.photos.analysis_presentation();
        let review = notify.clone();
        let prepare = async move |receipt: &tool::Installation| {
            workflow
                .sampling_review(document, activity, None, &access, receipt, review)
                .await
        };
        analyze
            .install(operation, &context, prepare, notify)
            .unwrap();
    }

    pub(in crate::editor) fn prepared_analysis_review(
        &mut self,
        approved: Approved,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        let analyze = &self.document._analysis;
        let operation = analyze.operation(self.analysis_inputs(), &context, Phase::Preparing);
        let decision = operation.open_review(approved, &context);
        analyze
            .install(
                operation,
                &context,
                async move |_| decision.await.ok(),
                self.document.photos.analysis_presentation(),
            )
            .unwrap();
        self.document.photos.analysis_event(Event::Reviewing);
    }

    pub(in crate::editor) fn start_reviewed_fit(
        &mut self,
        request: Request,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        let analyze = &self.document._analysis;
        let operation = analyze.operation(self.analysis_inputs(), &context, Phase::AutomaticFit);
        let confirmed = operation.begin_fit(request, &context).unwrap();
        analyze
            .install(
                operation,
                &context,
                async move |_| Some(confirmed),
                self.document.photos.analysis_presentation(),
            )
            .unwrap();
    }

    pub(in crate::editor) fn analysis_replaces_photos(&self) -> bool {
        replaces_photos(&self.document.accepted())
    }

    pub(in crate::editor) fn accept_analysis(
        &mut self,
        request: &Request,
        result: Result<Option<Box<Outcome>>, String>,
        cancelled: bool,
    ) {
        let accepted = accept(
            &self.document.editing.writer(),
            &self.status.handle(),
            request,
            result,
            cancelled,
        );
        self.document
            .photos
            .analysis_event(Event::Finished { accepted });
    }
}
