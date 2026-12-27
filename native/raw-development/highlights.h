#pragma once
#include <algorithm>
#include <array>
#include <cmath>

namespace antitone {

// Read only from the original demosaiced raster. A repaired neighbour is neither
// a measurement of scene colour nor evidence of additional clipping.
class HighlightRepair {
public:
    using RGB = std::array<float, 3>;

    // Capture whites determine headroom and neutral ordering independently
    // of any rounding in the developed clipping thresholds.
    HighlightRepair(int width, int height, RGB threshold, RGB to_capture, RGB white)
        : width(width), height(height), threshold(threshold), to_capture(to_capture) {
        for (int c = 0; c < 3; ++c) {
            if (!(threshold[c] > 0 && std::isfinite(threshold[c]) && to_capture[c] > 0 &&
                  std::isfinite(to_capture[c]) && white[c] > 0 && std::isfinite(white[c])))
                return;
            if (white[c] > white[anchor])
                anchor = c;
        }
        // Skip extreme capture ratios rather than extrapolating unsupported headroom.
        available = white[anchor] / std::min({white[0], white[1], white[2]}) <= 256.f;
    }

    bool supported() const {
        return available;
    }

    // Avoid allocating a replacement raster when clipping requires no lift.
    template <typename Read> bool changes_row(int y, const Read &read) const {
        for (int x = 0; x < width; ++x) {
            auto pixel = read(x, y);
            // Keep the cheap rejection in this loop. Calling apply here can
            // turn it into an out-of-line call for every pixel on both passes.
            if (near_white(pixel) && repair_neighbourhood(x, y, pixel, read))
                return true;
        }
        return false;
    }

    template <typename Read> bool apply(int x, int y, RGB &pixel, const Read &read) const {
        return near_white(pixel) && repair_neighbourhood(x, y, pixel, read);
    }

private:
    static constexpr float transition = 0.06f;

    bool near_white(const RGB &pixel) const {
        return pixel[0] >= (1 - transition) * threshold[0] ||
               pixel[1] >= (1 - transition) * threshold[1] ||
               pixel[2] >= (1 - transition) * threshold[2];
    }

    template <typename Read>
    bool repair_neighbourhood(int x, int y, RGB &pixel, const Read &read) const {
        RGB sum{};
        int hits[3]{};
        int count = 0;
        for (int row = std::max(y - 1, 0); row <= std::min(y + 1, height - 1); ++row) {
            for (int col = std::max(x - 1, 0); col <= std::min(x + 1, width - 1); ++col) {
                const auto sample = read(col, row);
                for (int c = 0; c < 3; ++c) {
                    sum[c] += sample[c];
                    hits[c] += sample[c] >= threshold[c];
                }
                ++count;
            }
        }
        if (!hits[0] && !hits[1] && !hits[2])
            return false;

        // A sparse clipping boundary warrants a narrower transition than a plateau.
        RGB weight{}, mean{}, root{};
        for (int c = 0; c < 3; ++c) {
            if (hits[c]) {
                const float band = transition * hits[c] / count;
                weight[c] = std::clamp(1.f + (pixel[c] / threshold[c] - 1.f) / band, 0.f, 1.f);
            }
            mean[c] = sum[c] * to_capture[c] / count;
            root[c] = std::cbrt(mean[c]);
        }

        // In neutral light the channel with the highest balanced white clips last.
        // Use it as a floor for the other two only to the extent that both are lost.
        const float neutral = pixel[anchor] * to_capture[anchor];
        const float joint = std::min(weight[(anchor + 1) % 3], weight[(anchor + 2) % 3]);
        bool changed = false;
        for (int c = 0; c < 3; ++c) {
            if (!weight[c])
                continue;
            const int a = (c + 1) % 3;
            const int b = (c + 2) % 3;
            const float opposed = (root[a] + root[b]) * 0.5f;
            // Keep a constant plateau exact despite the cube-root round trip.
            const float estimate = mean[a] == mean[b] ? mean[a] : opposed * opposed * opposed;
            const float target = estimate / to_capture[c];
            const float lift = weight[c] * (target - pixel[c]);
            const float neutral_lift =
                c == anchor ? 0.f : joint * (neutral / to_capture[c] - pixel[c]);
            const float repaired = pixel[c] + std::max({0.f, lift, neutral_lift});
            changed |= repaired > pixel[c];
            pixel[c] = repaired;
        }
        return changed;
    }

    int width, height;
    RGB threshold, to_capture;
    int anchor = 0;
    bool available = false;
};

} // namespace antitone
