#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdexcept>
#include <vector>

namespace antitone_dng {
inline void require(bool condition, const char *message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

template <class T> struct Slice {
    const T *data;
    size_t count;

    static Slice of(const std::vector<T> &values) {
        return {values.data(), values.size()};
    }
};
} // namespace antitone_dng

struct AntitoneDngLinearTags {
    int32_t matrix[9][2];
    uint32_t version, preview_depth;
    char software[128], unique_model[128], page_name[32];
    antitone_dng::Slice<uint8_t> preview_icc;
};

struct AntitoneDngSensor;

struct AntitoneDngOptions {
    uint32_t max_pixels;
    uint32_t preview_edge;
    // The synchronous call borrows an atomic cancellation token.
    int (*cancelled)(const void *);
    const void *cancel_context;
    // Decode alone requests writable original samples, borrowed until return.
    uint16_t *(*allocate_samples)(void *, size_t, uint32_t);
    void *sample_context;
};

struct AntitoneDngCapture {
    char make[64], model[64];
    uint8_t capture_time[20];
    uint32_t bits_per_sample;
    uint8_t cfa[4];
};

struct AntitoneDngPreview {
    const uint8_t *data, *icc;
    uint32_t bytes, icc_bytes, width, height, orientation;
    uint32_t color_space; // EXIF convention: 1 sRGB, 2 Adobe RGB, 0 unknown.
    uint32_t bits;        // 0 for encoded JPEG; 8 or 16 for interleaved RGB.
    uint32_t big_endian;
};

struct AntitoneDngView {
    uint32_t width, height, raw_width, raw_height;
    uint32_t active_left, active_top;
    uint32_t crop_left, crop_top, crop_width, crop_height, orientation;
    AntitoneDngCapture capture;
    AntitoneDngPreview preview;
    const AntitoneDngSensor *sensor;
};

enum class AntitoneDngOperation : uint32_t { CaptureTime, Preview, InspectSensor, Decode };

extern "C" {
// The owner backs metadata and preview slices. Decoded samples go to the caller's allocation.
// Status 1 is cancellation, 2 is rejection/failure. No partial result is published.
int antitone_dng_read(AntitoneDngOperation operation, const char *path,
                      const AntitoneDngOptions *options, void **owner, AntitoneDngView *view,
                      char *error, size_t error_size);
void antitone_dng_close(void *owner);
}
