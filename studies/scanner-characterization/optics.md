# Optical donors from Kodak density plots

The [scanner and reference-negative fits](../../scripts/film/README.md#scanner-bank) use **observations from plots**, not the fitted dyes of the selectable stocks. A still-film plot supplies an absolute minimum and an absolute midscale neutral. A Vision3 plot supplies three relative dye densities. Neither establishes the dye amounts of a particular neutral.

## Prepare the observations

Use Python 3.12 and the [film packages](../../scripts/film/requirements.txt). If you already have the eight external JSON records, start at the second command. Only the first command needs PyMuPDF 2.2 and local copies of the eight PDFs marked **external** below. Use the filenames at the ends of the source URLs. The [manifest](optics-sources.json) identifies editions by SHA-256; `library` links a source to its existing [measurement record](../../assets/materials/measurements/) for the citation and readings.

```sh
python -m scripts.film.donor_inputs --sheets /path/to/sheets --output .cache/donor-readings
python -m scripts.film.donor_inputs --measurements .cache/donor-readings --output .cache/donors
```

Both destinations must be fresh. The [reader](../../scripts/film/donor_inputs.py) checks each PDF before using edition-specific drawing numbers. It writes one attributed JSON record per external plot, with wavelength in nm and one row per 5 nm. Keep these records private along with the supplied sheets. The source documents carry the following copyright notices; none of the ten editions reviewed gives a clear redistribution grant for additional digitizations. The existing readings and the availability of a mirror do not establish such a grant.

| Film | Spectral dye density figure | Copyright notice | Readings used (nm) |
| --- | --- | --- | --- |
| Ektar 100 | E-4046 p. 4 | Kodak Alaris 2016 | External 400–685 |
| Gold 200 | E-7022 p. 4, March 2022 | Kodak Alaris 2021/2022 | [Library](../../assets/materials/measurements/kodak_gold_200.json) 400–700 |
| Portra 160 | E-4051 p. 4 | Kodak Alaris 2016 | External 400–700 |
| Portra 400 | E-4050 p. 4 | Kodak Alaris 2016 | [Library](../../assets/materials/measurements/kodak_portra_400.json) 400–700 |
| Portra 800 | E-4040 p. 5 | Kodak Alaris 2016 | External 400–700 |
| Ultra Max 400 | E-7023 p. 4 | Kodak Alaris 2016 | External 405–700 |
| Vision3 50D | H-1-5203t p. 5 | Eastman Kodak 2011 | [Library](../../assets/materials/measurements/kodak_vision3_50d.json) 405–700, external 705–755 |
| Vision3 250D | H-1-5207t p. 4 | Eastman Kodak 2009 | External 405–780 |
| Vision3 200T | H-1-5213t p. 5 | Eastman Kodak 2010 | External 405–780 |
| Vision3 500T | H-1-5219t p. 4 | Eastman Kodak 2007 | External 405–780 |

## Check or revise a reading

`frame` and `paths` index PyMuPDF drawings from zero on the numbered page (first page = 1). A split path lists `[drawing, first item, stop before item]` slices; `null` runs to the end. Read vector centrelines by linear interpolation in wavelength:

- Still plots span 400–700 nm and 0–2.5 diffuse density. Sample each line or cubic at 80 evenly spaced parameter values including both ends. Round the outer wavelengths to nearest nm and keep only the overlap of minimum and midscale. Ultra Max has no paired reading at 400 nm.
- Vision3 plots span 400–800 nm and −0.2–1.8 density. Use line endpoints and 101 samples per cubic. Keep the study’s comparison intervals in the table, not the full frame. Record peak-normalized CMY above minimum to six decimals, retaining small negative values. On 5219, assign cyan to long-wave absorption and yellow to short-wave absorption, opposite the apparent labels.

For an experiment, copy the external records, edit `samples` and note the change alongside the method. Keep the citation, page, columns and grid. The packing command reports changed readings instead of replacing them. Each `samples_sha256` covers rows including nm in row-major little-endian float64, joining both portions of 5203. The precision preserves the digitization, not measurement accuracy.

## From readings to the fit

Packing subtracts minimum from midscale, holds endpoints across the 380–780 nm fitting grid and marks only paired still readings as supported. The 5203 tail matters for exact archive identity but lies beyond all supported still wavelengths. Compare `optics.npz` with `scanner.optics_sha256` in [provenance](../../assets/scan/provenance.json). Pass it to the fit as `--optics`; [dye adjustment](../../scripts/film/optics.py) happens there, after preparation.
