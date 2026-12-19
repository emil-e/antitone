use serde::Serialize;

use crate::sys::GpuMemory;

pub(super) const MIB: u64 = 1024 * 1024;
pub(super) const MAX_MIB: u64 = usize::MAX as u64 / MIB;

/// Optional retained storage, not total process memory or an allocation permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct CacheLimits {
    pub cpu_bytes: u64,
    pub gpu_bytes: u64,
}

pub(super) fn whole_mib(bytes: u64) -> u64 {
    bytes.min(MAX_MIB * MIB) / MIB * MIB
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hardware {
    pub ram_bytes: Option<u64>,
    pub gpu: GpuMemory,
}

impl Hardware {
    /// Hardware fractions select starting retention defaults, not live allocation headroom.
    pub fn defaults(self) -> CacheLimits {
        let ram = self.ram_bytes.filter(|&bytes| bytes != 0);
        let cpu = ram.map_or(1024 * MIB, |bytes| bytes / 4);
        let gpu = match self.gpu {
            GpuMemory::Unified => ram.map_or(256 * MIB, |bytes| bytes / 16),
            GpuMemory::Discrete { dedicated_bytes } => dedicated_bytes
                .filter(|&bytes| bytes != 0)
                .map_or(256 * MIB, |bytes| bytes / 4),
            GpuMemory::Unknown => 256 * MIB,
        };
        CacheLimits {
            cpu_bytes: whole_mib(cpu),
            gpu_bytes: whole_mib(gpu),
        }
    }

    /// Allow one active source to use the hardware GPU share, independently of Settings.
    /// Keep the evaluator's baseline on smaller devices and when capacity is unknown.
    pub fn source_texture_bytes(self) -> u64 {
        self.defaults()
            .gpu_bytes
            .max(crate::evaluation::Context::DEFAULT_SOURCE_TEXTURE_LIMIT)
    }

    /// One eighth of the hardware GPU default, independent of user evaluation limits.
    /// The floor fits 36 square 256px inspection cards (three float4 rasters each).
    pub fn thumbnail_bytes(self) -> usize {
        (self.defaults().gpu_bytes / 8).clamp(128 * MIB, 512 * MIB) as usize
    }

    pub fn current(device: Option<&wgpu::Device>) -> Self {
        let gpu = crate::sys::gpu_memory(device);
        let bytes = crate::sys::physical_memory();
        Self {
            ram_bytes: (bytes != 0).then_some(bytes),
            gpu,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::GpuMemory;

    #[test]
    fn starting_defaults_distinguish_shared_ram_dedicated_vram_and_unknown_capacity() {
        let limits = Hardware {
            ram_bytes: Some(48 << 30),
            gpu: GpuMemory::Unified,
        }
        .defaults();
        assert_eq!(
            limits,
            CacheLimits {
                cpu_bytes: 12 << 30,
                gpu_bytes: 3 << 30
            }
        );
        let discrete = Hardware {
            ram_bytes: Some(48 << 30),
            gpu: GpuMemory::Discrete {
                dedicated_bytes: Some(8 << 30),
            },
        }
        .defaults();
        assert_eq!(
            discrete,
            CacheLimits {
                cpu_bytes: 12 << 30,
                gpu_bytes: 2 << 30
            }
        );
        for gpu in [
            GpuMemory::Unknown,
            GpuMemory::Discrete {
                dedicated_bytes: None,
            },
            GpuMemory::Discrete {
                dedicated_bytes: Some(0),
            },
        ] {
            assert_eq!(
                Hardware {
                    ram_bytes: Some(48 << 30),
                    gpu
                }
                .defaults()
                .gpu_bytes,
                256 * MIB
            );
        }
        for ram in [None, Some(0)] {
            assert_eq!(
                Hardware {
                    ram_bytes: ram,
                    gpu: GpuMemory::Unified
                }
                .defaults(),
                CacheLimits {
                    cpu_bytes: 1024 * MIB,
                    gpu_bytes: 256 * MIB
                }
            );
        }
    }

    #[test]
    fn source_texture_allowance_scales_with_gpu_memory_but_preserves_the_baseline() {
        let allowance = |gib: u64, gpu| {
            Hardware {
                ram_bytes: Some(gib << 30),
                gpu,
            }
            .source_texture_bytes()
        };
        assert_eq!(allowance(48, GpuMemory::Unified), 3 << 30);
        let discrete = GpuMemory::Discrete {
            dedicated_bytes: Some(8 << 30),
        };
        assert_eq!(allowance(48, discrete), 2 << 30);
        assert_eq!(allowance(8, GpuMemory::Unified), 768 * MIB);
        assert_eq!(allowance(48, GpuMemory::Unknown), 768 * MIB);
    }

    #[test]
    fn thumbnail_allowance_fits_a_roll_but_does_not_scale_without_bound() {
        let unified = |gib: u64| {
            Hardware {
                ram_bytes: Some(gib << 30),
                gpu: GpuMemory::Unified,
            }
            .thumbnail_bytes()
        };
        assert_eq!(unified(8), 128 << 20);
        assert_eq!(unified(32), 256 << 20);
        assert_eq!(unified(128), 512 << 20);
        let discrete = Hardware {
            ram_bytes: Some(64 << 30),
            gpu: GpuMemory::Discrete {
                dedicated_bytes: Some(8 << 30),
            },
        };
        assert_eq!(discrete.thumbnail_bytes(), 256 << 20);
    }

    #[test]
    fn cache_limits_round_down_to_whole_mib_within_the_byte_counter_range() {
        assert_eq!(whole_mib(0), 0);
        assert_eq!(whole_mib(2 * MIB - 1), MIB);
        assert_eq!(whole_mib(u64::MAX), MAX_MIB * MIB);
        assert_eq!(
            Hardware {
                ram_bytes: Some(1),
                gpu: GpuMemory::Unified
            }
            .defaults()
            .cpu_bytes,
            0
        );
    }
}
