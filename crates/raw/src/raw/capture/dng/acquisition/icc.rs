use glam::{DMat3, DVec3};
use lcms2::{Flags, Intent, PixelFormat, Profile, Tag, TagSignature, Transform};

pub(super) fn silverfast(bytes: &[u8], model: &str, unique_model: &str) -> Option<DMat3> {
    let description = scanner_description(bytes)?;
    let name = description
        .strip_prefix("SFprofT (")
        .or_else(|| description.strip_prefix("SF_T ("))?
        .strip_suffix(')')?;
    // The scanner model can include a film holder, while the profile names
    // the optics (hyphenated model number followed by ED).
    let same_optics = name.strip_suffix(" ED").is_some_and(|lens| {
        let Some((body, _)) = model.split_once(" FH-") else {
            return false;
        };
        body.chars().any(|c| c.is_ascii_digit()) && lens.replace('-', "") == body
    });
    if name.is_empty() || !(name == model || name == unique_model || same_optics) {
        return None;
    }

    let profile = Profile::new_icc(bytes).ok()?;
    if !matches!(profile.read_tag(TagSignature::AToB1Tag), Tag::Pipeline(_)) {
        return None;
    }
    let transform = Transform::<[f64; 3], [f64; 3]>::new_flags(
        &profile,
        PixelFormat::RGB_DBL,
        &Profile::new_xyz(),
        PixelFormat::XYZ_DBL,
        Intent::RelativeColorimetric,
        Flags::NO_OPTIMIZE,
    )
    .ok()?;
    slopes(|input| {
        let mut output = [[0.; 3]];
        transform.transform_pixels(&[input.to_array()], &mut output);
        DVec3::from_array(output[0])
    })
}

// Little CMS resolves missing tags and can fall back to a matrix. Check the
// actual declarations first: a v2 scanner profile with one RGB -> XYZ LUT
// shared by all three intents. This is identification, not LUT evaluation.
fn scanner_description(bytes: &[u8]) -> Option<&str> {
    fn word(bytes: &[u8]) -> Option<usize> {
        Some(u32::from_be_bytes(*bytes.first_chunk()?) as usize)
    }
    if bytes.len() < 132
        || word(bytes)? != bytes.len()
        || bytes[8] != 2
        || &bytes[12..24] != b"scnrRGB XYZ "
        || &bytes[36..40] != b"acsp"
        || bytes[48..56] != [0; 8]
    // No competing device manufacturer/model IDs.
    {
        return None;
    }
    let count = word(&bytes[128..])?;
    if count > 64 {
        return None;
    }
    let end = 132 + count * 12;
    let mut tags = std::collections::BTreeMap::new();
    for entry in bytes.get(132..end)?.as_chunks::<12>().0 {
        let sig = entry.first_chunk::<4>()?;
        let offset = word(&entry[4..])?;
        let len = word(&entry[8..])?;
        let data = bytes.get(offset..offset.checked_add(len)?)?;
        if offset < end
            || !offset.is_multiple_of(4)
            || len < 8
            || sig.starts_with(b"D2B")
            || tags.insert(sig, data).is_some()
        {
            return None;
        }
    }
    let lut = *tags.get(b"A2B1")?;
    if lut != *tags.get(b"A2B0")?
        || lut != *tags.get(b"A2B2")?
        || lut.len() < 52
        || &lut[..4] != b"mft2"
        || lut[8..10] != [3, 3]
    {
        return None;
    }
    let grid = usize::from(lut[10]);
    let input = usize::from(u16::from_be_bytes([lut[48], lut[49]]));
    let output = usize::from(u16::from_be_bytes([lut[50], lut[51]]));
    if grid < 2 || input < 2 || output < 2 || lut.len() != 52 + 6 * (input + grid.pow(3) + output) {
        return None;
    }
    let desc = tags.get(b"desc")?;
    if &desc[..4] != b"desc" {
        return None;
    }
    let n = word(&desc[8..])?;
    if n > 160 {
        return None;
    }
    std::ffi::CStr::from_bytes_with_nul(desc.get(12..12 + n)?)
        .ok()?
        .to_str()
        .ok()
}

const D50: DVec3 = DVec3::new(0.9642, 1., 0.8249);

// Local inverse log slopes, never a pixel transform. Probe at neutral PCS
// values, not equal RGB codes. Row normalization removes channel gain.
fn slopes(xyz: impl Fn(DVec3) -> DVec3) -> Option<DMat3> {
    let density = |q: DVec3| {
        let encoded = q.map(|v| 10_f64.powf(-v / 2.2));
        let relative = xyz(encoded) / D50;
        (relative.is_finite() && relative.min_element() > 0.).then(|| -relative.map(f64::log10))
    };
    let inverse = |q, step| {
        let column = |delta| Some((density(q + delta)? - density(q - delta)?) / (2. * step));
        let j = DMat3::from_cols(
            column(DVec3::X * step)?,
            column(DVec3::Y * step)?,
            column(DVec3::Z * step)?,
        );
        let inv = j.try_inverse()?;
        (inv.is_finite() && inv.to_cols_array().iter().all(|v| v.abs() < 10.)).then_some(inv)
    };

    let mut sum = DMat3::ZERO;
    for level in [0.08_f64, 0.18, 0.35] {
        let target = DVec3::splat(-level.log10());
        let mut q = target;
        for _ in 0..14 {
            let step = inverse(q, 0.018)? * (density(q)? - target);
            q = (q - step.clamp(DVec3::splat(-0.24), DVec3::splat(0.24)))
                .clamp(DVec3::splat(0.012), DVec3::splat(3.8));
        }
        if !density(q)?.abs_diff_eq(target, 0.002) || q.min_element() < 0.025 {
            return None;
        }
        let response = inverse(q, 0.025)?;
        let neutral = response * DVec3::ONE;
        if neutral.min_element() < 0.1 {
            return None;
        }
        sum += DMat3::from_diagonal(neutral.recip()) * response;
    }
    let result = sum / 3.;
    (result.is_finite()
        && result.determinant() > 0.1
        && result.to_cols_array().iter().all(|v| v.abs() < 5.))
    .then_some(result)
}
