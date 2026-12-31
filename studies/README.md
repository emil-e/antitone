# Investigating Antitone’s models

A generated asset is a build product. The observations, derivation and evidence supporting it are the source. A regression test tells us when a result has changed. A study helps us decide whether to adopt the change.

| Question | What can I reproduce? |
| --- | --- |
| [How does a camera read a developed negative?](scanner-characterization/) | With external references: the measured-film comparison and six white-light fits. The fitted RGB bands are private; a synthetic alternative runs without them. |
| [How do we separate film records and recover scene colour?](film-basis/) | From the checkout: combine fitted matrices into the starting pair. With external charts and references: refine it and test transfer across stocks. Some earlier simulations are missing. |
| [How much should one layer inhibit another?](interlayer-inhibition/) | Compare four development laws against externally supplied bracketed chart readings. |
| [How well can RGB predict film exposure?](spectral-reconstruction/) | From the checkout: regenerate the exposure grids. With external reflectances: compare them to direct spectral integration. |

## Changing a model

First reproduce the reference result. Change one input or assumption and rerun the comparison on the same population. Inspect individual groups as well as pooled error. If the population or metric changes, run both models under the new protocol. Record which observations informed the choice and which, if any, were independent tests.

For example, improved camera sensitivities might change the scanner fit. Compare the candidate on the same developed negatives before using it to infer new chart densities. Then compare the film matrices on the same patches, keeping selection fixed. Updating the scanner alone does not refit those matrices. Conversely, changing development affects simulated negatives but cannot change a measured transmission. Check the [downstream receivers](../scripts/film/README.md) before installing a new basis.

## Keeping a study useful

- Describe the question, plausible alternatives, decision and known regressions here. Keep a compact numerical baseline with units, exclusions, weighting and commands to regenerate it. Explain what the comparison cannot distinguish.
- Give each observation one home. Link to [editable measurements](../assets/materials/measurements/) rather than copying them. Identify the publication, edition and figure, units, sampling, tracing method and corrections. Keep measurements separate from inferred curves, fitted parameters and synthetic controls.
- Identify external inputs by source, version, terms and digest. For private evidence, specify the access boundary, file contents and the earliest reproducible step. Keep authorized originals and irreplaceable intermediate results in protected storage outside the checkout. Reserve `.cache/` for disposable products.
- Keep reusable derivations with the [authoring tools](../scripts/film/), comparisons in [benchmarks](../scripts/film/benchmarks/) and small correctness controls with the tests. Keep the installed asset’s identity and production recipe in its own provenance. A candidate, even one that agrees numerically, is not the installed file.
