use super::*;
use std::pin::Pin;

pub(in crate::editor) type Work<I, T> =
    Box<dyn FnOnce(I, Cancellation) -> Pin<Box<dyn Future<Output = Result<Option<T>, String>>>>>;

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
    editor.document.analysis_preparation_work = Some(work);
    reply
}

pub(in crate::editor) fn fitting(editor: &mut Editor) -> Reply<Request, Box<Outcome>> {
    let (work, reply) = reply();
    editor.document.analysis_fit_work = Some(work);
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
        editor.document.spatial = crate::spatial_metadata::Store::restored(metadata);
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

impl Editor {
    pub(in crate::editor) fn analysis_request(&self) -> Option<Document> {
        self.can_request_analysis().then(|| self.document.capture())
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
        self.document
            .set_analysis_operation(Some(Operation::new(Phase::Review)));
        let activity = self.begin_analysis_preparation();
        let cancelled = self
            .document
            .analysis_operation()
            .unwrap()
            .cancelled
            .clone();
        let retire = cancelled.cancel_on_drop();
        let task = cx.spawn(move |cx| async move {
            let _retire = retire;
            sampling_review(document, activity, cancelled, Mode::Manual, cx).await;
        });
        self.document.analysis_operation_mut().unwrap().task = task;
    }

    pub(in crate::editor) fn prepared_analysis_review(
        &mut self,
        approved: Approved,
        cx: &UiContext<'_, Self>,
    ) {
        let operation = Operation::new(Phase::Review);
        let cancelled = operation.cancelled.clone();
        let retire = cancelled.cancel_on_drop();
        self.document.set_analysis_operation(Some(operation));
        let decision = self.open_analysis_review(approved);
        let task = cx.spawn(move |cx| async move {
            let _retire = retire;
            await_review(decision, cancelled, &cx).await;
        });
        if let Some(operation) = self.document.analysis_operation_mut() {
            operation.task = task;
        }
    }

    pub(in crate::editor) fn start_reviewed_fit(
        &mut self,
        request: Request,
        cx: &UiContext<'_, Self>,
    ) {
        let operation = Operation::new(Phase::Review);
        let cancelled = operation.cancelled.clone();
        let retire = cancelled.cancel_on_drop();
        self.document.set_analysis_operation(Some(operation));
        let Some(fit) = self.begin_analysis_fit(request.document.project.sources.len()) else {
            self.document.set_analysis_operation(None);
            return;
        };
        let task = cx.spawn(move |cx| async move {
            let _retire = retire;
            fit_and_accept(request, fit, cancelled, &cx).await;
        });
        self.document.analysis_operation_mut().unwrap().task = task;
    }
}
