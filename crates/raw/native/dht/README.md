# GPU demosaicing: Bayer DHT and X-Trans

Antitone embeds two WGSL ports from LibRaw 0.22.3 under its GNU Lesser General Public License version 2.1 option. Both shaders are distributed without warranty; see [LICENSE.LGPL-2.1](LICENSE.LGPL-2.1) for the terms covering them and their use.

- **`dht.wgsl`** derives from [Bayer DHT](https://github.com/LibRaw/LibRaw/blob/cf02d66eb5c19d4e46df7aee0582e47a4918509a/src/demosaic/dht_demosaic.cpp), copyright 2013 Anton Petrusevich.
- **`xtrans.wgsl`** derives from [Frank Markesteijn’s X-Trans algorithm](https://github.com/LibRaw/LibRaw/blob/cf02d66eb5c19d4e46df7aee0582e47a4918509a/src/demosaic/xtrans_demosaic.cpp) and [LibRaw’s CIELAB conversion](https://github.com/LibRaw/LibRaw/blob/cf02d66eb5c19d4e46df7aee0582e47a4918509a/src/demosaic/ahd_demosaic.cpp), copyright 2019–2025 LibRaw LLC, incorporating `dcraw.c`, copyright 1997–2018 Dave Coffin.

## Antitone modifications (2026-12-29)

Both ports reconstruct floating-point camera RGB on the active sensor grid, preserving signed measurements and clipping evidence. Bayer DHT uses three snapshot passes for defective samples and separate direction refinements instead of scan-order feedback. Near sensor borders or the positive floor needed for ratios, it estimates missing channels from measured neighbours.

X-Trans processes four directions together, compares the initial and refined candidates in a fixed colour basis and uses local estimates at sensor edges. Neither candidate selection nor reconstruction clips to sensor white.

## Source and rebuilding

Packages include both shaders and their Rust bindings and pass schedules (`bayer.rs` and `xtrans.rs`) in `Licenses/Demosaic/`. The Rust files are Antitone code under GPL-3.0-only. [SOURCES.txt](SOURCES.txt) lists the checkout paths. To use a modified shader, follow the build instructions linked from the release’s `SOURCES.md`, edit the source in that checkout and run `cargo build-app`. Editing the packaged copies leaves the executable unchanged.
