# Authored RAW test data

These DNGs are original Antitone test data, generated entirely from integer constants by [the maintained recipe](../../../scripts/generate-raw-fixture.py). They contain no photograph, camera sample, private metadata or third-party image. Their shared synthetic identity is **Antitone Authored Bayer patches**; it does not represent a physical camera or film stock.

## Layout and metadata

- `patches.dng`: 98,950 bytes; little-endian classic TIFF/DNG 1.1, one uncompressed unsigned 16-bit CFA strip, 256×192 sensor sites.
- RGGB: `CFARepeatPatternDim=[2,2]`, `CFAPattern=[0,1,1,2]`, `CFAPlaneColor=[0,1,2]`, conventional rectangular layout. Plane indexes and the RGB plane-colour list are distinct.
- Scalar black 64, white 4095. `BlackLevelRepeatDim` is omitted, using its DNG default 1×1.
- `AsShotNeutral=[1,1,1]`; D65 `ColorMatrix1` is the XYZ→linear-sRGB camera matrix, stored as signed rationals. No second illuminant/calibration is needed for this declared basis.
- The active area covers the 256×192 sensor. Decode retains every site. GPU development uses the default crop (8,8,240,176) as the output frame, keeping sensor coordinates: the first camera pixel is (8,8), not (0,0). Orientation is top-left. No embedded preview, wall-clock value, random seed or path-dependent metadata.

The grid has four columns and three rows of 64×64 tiles. Values below are camera RGB **above black**; each sensor site stores its CFA channel plus 64:

| Row | Column 0 | Column 1 | Column 2 | Column 3 |
| --- | --- | --- | --- | --- |
| 0 | (3000,3000,3000), Dmin patch | (128,128,128), dense patch | (1000,1000,1000) | (2400,1200,600) |
| 1 | (1200,2400,600) | (600,1200,2400) | (3200,3200,3200), above base | (600,1000,1800) |
| 2 | (256,256,256) | (512,512,512) | (1024,1024,1024) | (2048,2048,2048) |

Tile joins use 32-pixel integer-rounded bilinear ramps. Sample the 16×16 cores at (24,24) and (88,24) to keep demosaicing support inside the uniform film-base and dense patches. Both decoder routes supply the mosaic to the same GPU developer. For these unclipped plateaus, expect unbalanced camera light of `(sensor − 64) / (4095 − 64)` per channel: 3000/4031 at base and 128/4031 at the dense patch. [Sensor and camera-light tests](../../../crates/core/tests/raw_dng.rs) check the stored codes exactly and the developed values against these ratios.

## Matching correction pair

`bare-light.dng` and `illuminated-patches.dng` are each 246,406 bytes, with 384×320 sensors and output frame (8,8,368,304). Other metadata matches the patch fixture. The three patch/correction files total 591,762 bytes.

The bare light has a nominal signal of 2400 in every channel. The scan repeats the twelve patch values across six columns and five rows, with the same smooth tile joins. Both multiply their nominal signal by the same channel-dependent affine illumination at pixel centres:

```text
u = (2*x + 1 - 384) / 384
v = (2*y + 1 - 320) / 320
RGB light = 1 + (0.08,-0.05,0.03)*u + (-0.04,0.06,0.08)*v
```

The recipe evaluates that field as exact integer ratios before rounding to sensor codes. All sites remain above black and below white. Accepted support (16,16,352,288) contains the image centre, where illumination is unity in all three channels.

[Correction tests](../../../crates/core/tests/raw_flat_field.rs) derive expected gains and patch values from this field. Their allowances account for authored sensor quantization and estimation, not captured output baselines.

## Analyze roll

`roll-0.dng` and `roll-1.dng` are each 524,934 bytes with 512×512 sensors and crop (8,8,496,496). Their neutral picture rectangle is (96,96,320,320): a two-axis signal ramp from 256 to 2048, with the second frame's picture signal multiplied by 3/4. A 32-pixel transition joins each picture to a broad neutral film-base plateau of 3000. The recipe uses integer arithmetic and the same camera basis as the other fixtures.

[Framework Analyze cases](../../../docs/development.md#roll-analysis) fit the plateau and ramp through the production sampling path. Corrected cases use the correction pair and a temporary second copy of the illuminated negative to meet roll sample minimums. Working-view cases use `roll-0.dng`'s 496×496 frame to exercise native-pixel navigation with a bounded viewport. The neutral ramp supplies known statistics, not photographic tonal-colour fitting or material identity.

## Embedded preview

`preview.dng` is 99,305 bytes. Its raw sensor pixels equal `patches.dng`; it adds an Exif sRGB declaration and a JPEG thumbnail IFD with orientation 6. The 16×8 baseline JPEG contains two authored neutral 8×8 blocks at codes 64 and 192. The maintained recipe encodes their DC-only coefficients with fixed quantization/Huffman tables; no downloaded image or general-purpose image encoder is needed.

The embedded preview can be read without developing camera light. Decoding with orientation produces an 8×16 display-referred placeholder with two known grey bands. It is a deterministic decoder/worker input, not a realistic proprietary-camera preview.

## Repair fixture

`dust-pair.dng` has two dark spots centred at (96,96) and (224,128) in a 320×224 uniform field. Each has a clean surround for donor search. Use Find dust to review the detected locations, create repairs by searching for donors, then exercise editing one and undoing the batch.

## Checks and maintenance

From the repository root after [setup](../../../docs/build-and-run.md#build-and-run), check the same stored sites through LibRaw and the DNG SDK without a GPU:

```sh
cargo test --locked --offline -p antitone --features raw --test raw_dng
cargo test --locked --offline -p antitone --features raw,dng-sdk --test raw_dng
```

Add GPU evaluation for camera-light, sampling and correction checks. The SDK run also exercises DNG opcodes and lossless JPEG. `raw_flat_field` is macOS-only.

```sh
cargo test --locked --offline -p antitone --features raw,gpu,project,render \
  --test raw_dng --test developed_source --test raw_flat_field
cargo test --locked --offline -p antitone --features raw,gpu,project,render,dng-sdk,export,ocio-reference \
  --test raw_dng --test developed_source --test raw_flat_field --test dng_integration
cargo test --locked --offline -p antitone-editor --lib authored_
python3 scripts/generate-raw-fixture.py --check
# Deliberate fixture maintenance only:
python3 scripts/generate-raw-fixture.py
```

Ordinary tests read the repository binaries; they never generate or download them. Exports and projects go to isolated temporary directories. The recipe uses only Python's standard library and `--check` compares bytes without writing.

Sensor-white acceptance and unusable-black rejection tests edit isolated temporary copies, never the repository data. Numerical gates and sample-adequacy checks live in the tests.

The `ocio-reference` comparisons share GPU-developed light with the production path. See [export checks](../../../docs/development.md#export-checks) for serialization and the [ImageIO diagnostic](../../../docs/diagnostics.md#preflight-and-independent-reopening) for independent TIFF reopening.

## Limits

Tag choices follow [DNG definitions](https://www.adobe.com/go/dng_spec). Successful decoding by either backend is not general DNG conformance.

Synthetic fixtures do not establish photographic correction/Analyze quality, desktop presentation, physical colour or realistic resource/performance acceptance. [Framework UI checks](../../../docs/development.md#framework-ui-regressions) address a separate boundary.
