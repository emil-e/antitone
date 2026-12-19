//! Share one admitted worker read without replacing already compiled consumers.
use super::*;

struct Input {
    value: Value,
    region: CellRegion,
    retain: bool,
}

fn single_input(preparation: &Preparation) -> Option<Input> {
    let PreparedWork::Produce(plan) = &preparation.work else {
        return None;
    };
    let [tile] = plan.tiles.as_slice() else {
        return None;
    };
    let mut missing = tile.fragment.work.iter().filter_map(|work| match work {
        Work::Produce { image, output } => Some((image.clone(), output)),
        Work::Upload { source, output } => Some((value::source(source.clone()), output)),
        _ => None,
    });
    let (value, output) = missing.next()?;
    if missing.next().is_some() || value.domain() != output.domain {
        return None;
    }
    let retain = match &tile.fragment.resources[output.resource.0] {
        Storage::Image { key, .. } if value.identity() == Some(key) => true,
        Storage::Buffer(_) => false,
        _ => return None,
    };
    Some(Input {
        value,
        region: output.region,
        retain,
    })
}

pub(super) fn acquire(
    worker: &Worker<'_>,
    plans: &[Preparation],
) -> Result<Option<Image<ImageLayout>>, Error> {
    let mut inputs: Vec<_> = plans.iter().filter_map(single_input).collect();
    // Lease at most one existing demand, never a bounding box. For the same
    // rectangle prefer a transient binding: if it is itself a requested root,
    // its reservation already owns the decision to retain it.
    inputs.sort_by_key(|input| {
        let cells = u64::from(input.region.width) * u64::from(input.region.height);
        (std::cmp::Reverse(cells), input.retain)
    });
    let shared = inputs.iter().enumerate().find_map(|(i, cover)| {
        let identity = cover.value.identity()?;
        inputs[i + 1..]
            .iter()
            .any(|other| {
                cover.region.contains_region(other.region)
                    && cover.value.domain() == other.value.domain()
                    && other.value.identity() == Some(identity)
            })
            .then_some((cover, identity))
    });
    let Some((cover, identity)) = shared else {
        return Ok(None);
    };

    let query = worker.query(cover.value.clone(), cover.region)?;
    let layout = worker.context.prepared_layout(&query)?;
    let pixels = worker.materialize_image(&query, layout, &mut WorkCounts::default())?;
    worker.working.finish_gpu()?;
    let image = Image {
        identity: identity.clone(),
        descriptor: Arc::new(layout),
        image: pixels,
    };
    worker.scope.publish(&image, cover.retain);
    Ok(Some(image))
}
