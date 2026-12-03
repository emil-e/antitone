# Shared film and picture metadata

Spatial metadata describes the developed source rather than a tool's preferred crop or sampling inset. Analyze and Auto-crop request the same document-owned preparation through normal source/CPU services. Ready regions are reused within the open document independently of either consumer's accepted choices. Authored workflow checks and cached replay are separate from photographic, physical-input and resource assessment.

## One description, independent consumers

The document owns reusable source-keyed data: picture regions, available film limits, holder-opening estimates, coarse film/holder/light/unknown classification and finished automatic sampling windows. Some components can be unavailable. Native observations remain distinct from fitted picture bounds; each boundary is measured, inferred, camera-limited or unresolved. Coordinates are developed source pixels, before user orientation/crop; planes use inward unit normals. Source pose and axis skew retain both transformed raster directions even when companion boundaries are absent; unequal scale and active-area origin are not discarded.

A camera-limited side records unavailable physical extent, not a measured line at the sensor edge. Missing film or holder coverage describes availability separately from where the original picture frame would be. Unknown data cannot certify a full frame. Coarse material labels and pooled holder limits are estimates, not exact contours or calibrated confidence probabilities.

Auto-crop derives nominal picture framing within the available camera raster, independently of film, holder and material exclusions. Its inward margin is a photographic choice. Analyze uses [film eligibility and reviewed picture areas](roll-analysis.md#1-choose-what-to-sample) to qualify original sample footprints. Both consumers leave shared facts unchanged.

Either feature triggers preparation when ready metadata does not match current inputs. Analyze-first leaves reusable data even if grading/review is subsequently cancelled. Auto-crop-first does not invoke Analyze or accept sampling. Browsing or changing grades/margins does not redetect compatible sources. Requests capture batch target IDs before awaiting preparation, so changed selection cannot retarget a queued operation. A queued Photo proposal belongs to its original manual Crop visit.

## Preparation and common dimensions

Captured acquisition supplies verified original camera sites, their captured locator and resolved development. Region detection consumes these source resources independently of grading and rendering resources. Preparation overlaps at most two acquisition/capture jobs, retaining shared [camera rasters](roll-analysis.md#review-uses-finished-detection) rather than full-image leases. Geometry bilinearly resamples the whole uncorrected raster to at most 768 pixels on its longest side, retaining the same active extent. Detection and fitting keep f32 camera RGB in source units, including fractional and above-white light; 65535 denotes nominal white, not a clipping sentinel. Geometric calculations remain f64. Statistics and GI retain their original camera sites. Geometry includes dark holder/film sites rather than using GI's eligibility mask; log-colour evidence needs positive light. Gradient comparisons are relative, and directional fitting estimates noise from the observed profile rather than an integer code step. A separate bound from the samples' f32 rounding intervals prevents coherent numerical residuals from becoming measured edges through pooling.

Measurement excludes the optional roll flat-field: embedded Sony/DNG development correction remains part of the source interpretation, not an optional measurement dependency. Grouping follows declared matching source geometry/raster and camera basis; the physical assumption is that transferring source-pixel extents is useful. Camera identity alone does not establish unchanged magnification or picture format, and this is not a new user-managed reference workflow.

Automatic sampling windows use the same captures, with pooled tightening of the conservative holder interior before publication. They remain distinct from nominal picture framing: weak statistical picture support can be useful when a photographic crop is unresolved. Analyze uses these suggestions to review the picture window without acquiring images or running another detector.

Recurring log-RGB peaks nominate roll film-base colours, with the pooled holder mask held fixed. For each colour, native line families and measured opposite-side extents nominate sizes independently of fitted crops. Each axis tries the overall median and the medians of a two-group split that minimizes absolute residuals. Groups need more than one observation to add a size; medians within one analysis cell share a search seed. Differently clipped photographs can supply complementary dimensions. Source IDs record the observations behind the chosen dimensions.

Framing fits rectangles to distributed directional edge evidence and a relative roll-size preference. Picture-to-rebate evidence helps a candidate; picture continuation and reversed transitions count against it; unavailable film supplies no edge evidence. Native line families, adjacent lines and roll-guided positions seed the search. When no placement qualifies at the initial angles, roll-guided positions can also be tested at nearby angles. Fine-tuning uses edge evidence and the size preference; comparison between placements also discounts the fraction of nominal area lost from the usable in-raster crop. That discount grows smoothly, so a slight clip costs much less than moving a substantial part of the picture off-camera. It does not shorten inferred sides during fine-tuning. If an axis remains unknown, camera-limited partial observations can still furnish visible coverage without inventing a physical side.

The roll objective sums the edge and size scores of the chosen per-photo placements for each tested colour and size. A bounded worker pool evaluates photos in parallel and collects results in source order; fixed limits on candidate cues and refinement bound the search rather than vetoing a crop. The winning result is the best candidate explored under those limits, not a certificate of the continuous global optimum. Inferred crop sides do not become dimension donors. The selected film-base colour still supplies the existing Analyze eligibility mask; its numerical Dmin is measured independently.

Camera-limit inference uses distributed photo-compatible edge support with local inward continuation. It is deliberately separate from transition measurement and does not require uniform darkness. Its current station/band settings are exploratory choices, not calibrated clipping uncertainty; ambiguous/missing support stays unresolved. Authored controls exercise all-clipped cases, a disconnected three-pixel edge strip, heterogeneous support, blanks and film cuts. These supplied-candidate controls do not prove native discovery or photographic accuracy.

Runtime estimates use measurements from the same roll they describe. The legacy fixed-size comparison remains test-only, with target exclusion upstream of its pooled calibration.

## Reuse and publication

Runtime metadata records source IDs, captured locators, development, measurement correction and a preparation version. Group results depend on that source set and its observations; a numerically reused source ID does not substitute for the original locator. Selecting, hiding, reordering, grading and changing consumer insets do not themselves change the observations.

A document-owned store retains immutable ready metadata. Camera rasters have document-scoped ownership separate from the region description and full-image LRU. Analyze can collect missing rasters without replacing finished regions; Auto-crop needs only the finished regions. Its request token belongs to that particular publication epoch: cancelled/superseded/foreign/closed requests cannot publish. Captured data snapshots retain no publication authority. Consumers capture only ready results matching current inputs. Completing a project write preserves live metadata and independent preparation.

DocumentScope owns the store and preparation task; immutable Document captures hold ready data without publication authority. Feature actions await [compatible ready regions](../crates/editor/src/editor/spatial.rs) through borrowed UiContext, then resume their own tools outside painting. Auto-crop's batch action belongs to the document; a Photo proposal belongs to its manual Crop draft. Retiring that draft drops its waiter while shared preparation continues; document replacement or application retirement cancels preparation. Running work retains its source leases through cleanup. Preparation acquires its own inputs through the shared source loader and retains bounded camera rasters. Publication validates captured inputs against the live document; Analyze verification and Auto-crop Apply also check supporting peers, including those not visible or targeted.

## Runtime evidence and saved choices

Automatic observations, fitted geometry and sampling suggestions live with the open document. Save writes accepted crops, analysis support and grading; Open starts without spatial evidence and prepares it when a consumer requests it. Saved analysis support feeds Analyze review; Auto-crop skips photographs without usable prepared framing. Preparation alone neither creates an undoable edit nor prompts for Save.

Shared preparation owns one cancellable modal and blocks ordinary UI file actions. The photo count tracks acquisition only; when detection is needed, the modal switches to indeterminate progress before processing the captured roll. An internal captured write can overlap preparation without cancelling it or replacing its live results. A consumer that becomes ready during the write resumes after completion; a failed write retains it until failure acknowledgement. [Project I/O](projects.md#prepare-before-replacing) owns accepted-state validation and failure-atomic writes.

## Checking the library

```sh
cargo test --locked --offline --features project --lib spatial_metadata
cargo test --locked --offline --release --features project --lib preparation_tests
cargo test --locked --offline --release --features project --lib
cargo test --locked --offline --features project --test project
cargo clippy --locked --offline --features project --lib --tests -- -D warnings
```

The opt-in `observe_spatial_metadata_cached_roll` check uses `raw,project`, an explicit version-1 protocol and a fresh ignored output directory. It reads frozen camera-code proxies and runs native line detection, not RAW development or the editor. This evidence predates corrected Sony/HDR/direct-DNG paths; agreement and marked-window accounting are not current-development or independent whole-picture acceptance. Native setup follows the normal [contributor workflow](native-development.md#reusing-native-builds).

Start in [spatial metadata](../src/spatial_metadata.rs), [preparation](../src/scan_regions/material/framing/mod.rs), [consumer geometry](../src/auto_crop.rs) and [project I/O](../src/project.rs).

## Evidence and remaining acceptance

Supplied candidates and cached camera-code replays exercise geometry and consumer consistency; photographic content preservation still needs independent marks on current corrected Sony, HDR and direct-DNG captures, including partial frames and neighbours. Bounded native searches and camera-continuation rules have no calibrated photographic error rate. Native keyboard/pointer use and aggregate preparation memory/latency remain separate checks in [diagnostics](diagnostics.md). Shared detection and Analyze's original-pixel numerical sampling remain separate workloads; bounded captures do not establish their aggregate resource acceptance.
