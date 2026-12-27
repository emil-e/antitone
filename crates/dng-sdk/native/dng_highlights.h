#pragma once
#include "dng_execution.h"
#include "dng_host.h"
#include "dng_image.h"
#include "dng_opcode_list.h"
#include "dng_opcodes.h"
#include "raw-development/highlights.h"
#include <atomic>

namespace antitone_dng {

template <typename Process>
void highlight_rows(dng_host &host, Execution &execution, int height, Process process) {
    execution.run(execution.threads(), [&](uint32 worker) {
        const int top = int(uint64(height) * worker / execution.threads());
        const int bottom = int(uint64(height) * (worker + 1) / execution.threads());
        for (int y = top; y < bottom; ++y) {
            if ((y - top) % 64 == 0)
                host.SniffForAbort();
            process(y);
        }
    });
}

// Returns the temporary scale to undo during final WB/output. This protects our
// reconstructed overrange through SDK warps without changing the opcodes.
inline double repair_highlights(dng_host &host, AutoPtr<dng_image> &image, Execution &execution,
                                const double *as_shot, const double *output_wb,
                                dng_opcode_list &later, double maximum_output) {
    // A requested output balance is not independent evidence of the source colour.
    // Missing/unsupported context must leave development usable, not invent a repair.
    for (unsigned c = 0; c < 3; ++c)
        if (!std::isfinite(as_shot[c]) || as_shot[c] <= 0)
            return 1.;
    unsigned warps = 0;
    for (uint32 i = 0; i < later.Count(); ++i)
        warps += later.Entry(i).OpcodeID() == 1 && !later.Entry(i).IsNOP();
    const double maximum_balance = std::max({as_shot[0], as_shot[1], as_shot[2]});
    const double optical_bound = std::pow(1.890625, warps);
    for (unsigned c = 0; c < 3; ++c)
        if (output_wb[c] * maximum_balance / as_shot[c] * optical_bound > maximum_output)
            return 1.;

    using RGB = antitone::HighlightRepair::RGB;
    const RGB gains = {float(as_shot[0]), float(as_shot[1]), float(as_shot[2])};
    const auto bounds = image->Bounds();
    const antitone::HighlightRepair repair(bounds.W(), bounds.H(), {1.f, 1.f, 1.f}, gains, gains);
    if (!repair.supported())
        return 1.;

    const float minimum = std::min({gains[0], gains[1], gains[2]});
    // Cubic absolute-weight norm <=1.890625. Use an exact power of two.
    const float scale =
        warps ? std::exp2(-std::ceil(std::log2(maximum_balance / minimum * optical_bound))) : 1.f;

    AutoPtr<dng_image> output;
    {
        // The SDK's simple image lends a view, not a copy. Keep it immutable
        // across worker boundaries until the entire replacement is complete.
        dng_const_tile_buffer input(*image.Get(), bounds);
        const auto read = [&](int x, int y) -> RGB {
            return {*input.ConstPixel_real32(y, x, 0), *input.ConstPixel_real32(y, x, 1),
                    *input.ConstPixel_real32(y, x, 2)};
        };
        std::atomic<bool> changed{false};
        highlight_rows(host, execution, bounds.H(), [&](int y) {
            if (!changed.load(std::memory_order_relaxed) && repair.changes_row(y, read))
                changed.store(true, std::memory_order_relaxed);
        });
        if (!changed)
            return 1.;

        output.Reset(host.Make_dng_image(bounds, 3, ttFloat));
        dng_dirty_tile_buffer tile(*output.Get(), bounds);
        highlight_rows(host, execution, bounds.H(), [&](int y) {
            for (int x = 0; x < bounds.r; ++x) {
                auto pixel = read(x, y);
                repair.apply(x, y, pixel, read);
                for (int c = 0; c < 3; ++c)
                    *tile.DirtyPixel_real32(y, x, c) = pixel[c] * scale;
            }
        });
    }
    image.Reset(output.Release());
    return scale;
}

} // namespace antitone_dng
