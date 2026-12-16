#pragma once
#include <stddef.h>
#include <stdint.h>

struct AntitoneDngOptions {
    uint64_t max_pixels;
    uint32_t threads; // Execution budget 1..8.
    uint32_t preview_edge;
    // Zero selects AsShotNeutral. Otherwise positive gains, normalized by their minimum.
    double wb[3];
    // May be invoked concurrently; callback/context must support atomic read-only checks.
    int (*cancelled)(const void *);
    const void *cancel_context;
};

struct AntitoneDngCapture {
    char make[64], model[64];
    uint8_t capture_time[20];
    uint32_t bits_per_sample;
    uint8_t cfa[4];
    double black, white;
};

struct AntitoneDngPreview {
    const uint8_t *data, *icc;
    uint32_t bytes, icc_bytes, width, height, orientation;
    uint32_t color_space; // EXIF convention: 1 sRGB, 2 Adobe RGB, 0 unknown.
    uint32_t bits;        // 0 for encoded JPEG; 8 or 16 for interleaved RGB.
    uint32_t big_endian;
};

struct AntitoneDngView {
    const float *rgb;
    uint32_t width, height, raw_width, raw_height;
    uint32_t active_left, active_top;
    uint32_t crop_left, crop_top, crop_width, crop_height, orientation;
    uint32_t applied[3], skipped[3];
    double wb[3], as_shot_wb[3], camera_to_xyz_d50[9];
    double daylight_to_xyz_d50[9], as_shot_to_xyz_d50[9];
    AntitoneDngCapture capture;
    AntitoneDngPreview preview;
    uint64_t retained_bytes;
    // Diagnostic wall timings.
    double sdk_area_seconds, warp_sdk_seconds;
    double total_seconds;
    uint32_t sdk_workers;
    uint64_t warp_tile_scratch_bytes;
};

enum class AntitoneDngOperation : uint32_t { Inspect, Develop, CaptureTime, Preview };

extern "C" {
// A completed owner contains immutable plain buffers, not a live SDK negative/host.
// Status 1 is cancellation, 2 is rejection/failure. No partial result is published.
int antitone_dng_read(AntitoneDngOperation operation, const char *path,
                      const AntitoneDngOptions *options, void **owner, AntitoneDngView *view,
                      char *error, size_t error_size);
void antitone_dng_close(void *owner);
}
