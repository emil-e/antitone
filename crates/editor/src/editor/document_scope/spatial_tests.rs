use super::*;
use crate::{
    project::Save,
    spatial_metadata::{CommonSize, Metadata, Region, RollRegions, SourceRegions, VERSION},
};

fn metadata(document: &Document, inset: f64) -> Metadata {
    let sources: Vec<_> = document
        .spatial_inputs()
        .into_iter()
        .map(|input| {
            let [x, y, w, h] = input.development.layout.active_area;
            let picture = Region {
                angle: 0.,
                skew: 0.,
                boundaries: [
                    [1., 0., f64::from(x) + inset],
                    [-1., 0., -(f64::from(x + w) - inset)],
                    [0., 1., f64::from(y) + inset],
                    [0., -1., -(f64::from(y + h) - inset)],
                ]
                .map(|plane| crate::spatial_metadata::Boundary::Measured { plane }),
            };
            SourceRegions {
                input,
                picture: Some(picture.clone()),
                observation: Some(picture),
                film: None,
                holder_opening: None,
                sampling: Default::default(),
                material: None,
            }
        })
        .collect();
    assert!(
        !sources.is_empty(),
        "the fixture must exercise real source-keyed data"
    );
    let value = Metadata {
        version: VERSION,
        roll: Some(RollRegions {
            white_balance: sources[0].input.development.white_balance,
            common_size: CommonSize::fit(&sources),
            sources,
        }),
    };
    value.validate().unwrap();
    value
}

fn publish(scope: &mut DocumentScope, metadata: Metadata) {
    let request = scope.photos.spatial.store().begin().unwrap();
    let document = scope.accepted();
    let inputs = document.spatial_inputs();
    assert!(
        scope
            .photos
            .spatial
            .store()
            .publish(request, metadata, &document.project, &inputs)
            .unwrap()
    );
}

fn authored() -> DocumentScope {
    let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let mut document = Document::default();
    document.import(&[path]).unwrap();
    document.into()
}

#[test]
fn automatic_regions_stay_in_memory_and_reopen_without_evidence_or_precision_fields() {
    let mut scope = authored();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("regions.antitone");
    let written = scope.capture().save(&path, Save::New).unwrap();
    scope.accept_save(written);
    let accepted = scope.accepted().project.clone();
    assert!(!scope.dirty());
    let regions = metadata(&scope.capture(), 8.);
    publish(&mut scope, regions.clone());
    assert_eq!(scope.accepted().project, accepted);
    assert!(
        !scope.dirty(),
        "automatic preparation is not an unsaved accepted edit"
    );
    assert_eq!(*scope.capture().spatial_metadata, regions);
    scope.capture().save(&path, Save::Replace).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(reopened.project, accepted);
    let payload: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(payload.get("spatial_metadata").is_none());
    assert!(payload["sources"][0].get("precision_floor").is_none());
    assert!(reopened.spatial_metadata.roll.is_none());
    assert_eq!(*scope.photos.spatial.ready(), regions);
    assert!(!reopened.dirty());
    let restored: DocumentScope = reopened.into();
    assert!(restored.photos.spatial.ready().roll.is_none());
}

#[test]
fn a_captured_save_excludes_later_regions_and_completion_preserves_the_live_result() {
    let mut scope = authored();
    let first = metadata(&scope.capture(), 8.);
    publish(&mut scope, first.clone());
    let captured = scope.capture();
    let second = metadata(&scope.capture(), 12.);
    publish(&mut scope, second.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captured.antitone");
    let saved = captured.save(&path, Save::New).unwrap();
    assert!(
        Document::open(&path)
            .unwrap()
            .spatial_metadata
            .roll
            .is_none()
    );
    scope.accept_save(saved);
    assert!(!scope.dirty());
    assert_eq!(*scope.capture().spatial_metadata, second);
    scope.capture().save(&path, Save::Replace).unwrap();
    assert!(
        Document::open(&path)
            .unwrap()
            .spatial_metadata
            .roll
            .is_none()
    );
}

#[test]
fn accepted_crop_survives_without_automatic_evidence() {
    let mut scope = authored();
    let id = scope.accepted().project.sources[0].id;
    let [x, y, width, height] = scope.accepted().fixture_area(id);
    let area = [x + 1, y + 1, width - 2, height - 2];
    scope.fixture().project.source_mut(id).unwrap().crop =
        Some(crate::crop::Crop::from_region(area.into()));
    let regions = metadata(&scope.capture(), 8.);
    publish(&mut scope, regions);
    let accepted = scope.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("accepted.antitone");
    scope.capture().save(&path, Save::New).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(reopened.project, accepted);
    assert!(reopened.spatial_metadata.roll.is_none());
}

#[test]
fn save_as_rebases_paths_without_rebinding_region_identity_or_replacing_publication_authority() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("original");
    let new = dir.path().join("moved-project");
    std::fs::create_dir(&old).unwrap();
    std::fs::create_dir(&new).unwrap();
    let raw = old.join("input.dng");
    std::fs::copy(
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        &raw,
    )
    .unwrap();
    let mut document = Document::default();
    document.import(std::slice::from_ref(&raw)).unwrap();
    let mut document = document
        .save(&old.join("original.antitone"), Save::New)
        .unwrap();
    document.project.sources[0].path = "input.dng".into();
    document.capture_source_files().unwrap();
    let mut scope: DocumentScope = document.into();
    let regions = metadata(&scope.capture(), 8.);
    publish(&mut scope, regions.clone());
    let path = new.join("save-as.antitone");
    let pending = scope.photos.spatial.store().begin().unwrap();
    scope.accept_save(scope.capture().save(&path, Save::New).unwrap());
    let document = scope.accepted();
    assert!(document.project.sources[0].path.is_relative());
    assert_ne!(
        document.project.sources[0].path,
        std::path::Path::new("input.dng")
    );
    assert!(crate::editor::document::same_path(
        &document
            .source_path(document.project.sources[0].id)
            .unwrap(),
        &raw
    ));
    let inputs = document.spatial_inputs();
    assert!(
        scope
            .photos
            .spatial
            .store()
            .publish(pending, regions.clone(), &document.project, &inputs)
            .unwrap()
    );
    assert_eq!(*scope.capture().spatial_metadata, regions);
    assert!(
        Document::open(&path)
            .unwrap()
            .spatial_metadata
            .roll
            .is_none()
    );
}
