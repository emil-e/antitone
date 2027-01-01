#pragma once

#include "dng_bridge.h"
#include "profile.h"

#include "dng_gain_map.h"
#include "dng_host.h"
#include "dng_ifd.h"
#include "dng_image.h"
#include "dng_lens_correction.h"
#include "dng_linearization_info.h"
#include "dng_memory_stream.h"
#include "dng_negative.h"
#include "dng_opcodes.h"
#include "dng_pixel_buffer.h"
#include "dng_tag_types.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <vector>

namespace antitone_dng {

struct GainMap {
    uint32_t area[4], pitch[2], plane, planes, size[2], map_planes;
    double spacing[2], origin[2];
    Slice<float> values;
};

struct Warp {
    double coefficients[3][6], center[2];
};

using Point = std::array<uint32_t, 2>;
using Rect = std::array<uint32_t, 4>;

struct Opcode {
    uint32_t id, marker, phase;
    Slice<Point> points;
    Slice<Rect> rectangles;
    GainMap gain;
    Warp warp;
};

} // namespace antitone_dng

struct AntitoneDngSensor {
    AntitoneDngProfile profile;
    uint32_t repeat[2];
    double linear_response_limit;
    antitone_dng::Slice<double> black, white, delta_h, delta_v;
    antitone_dng::Slice<uint16_t> table;
    antitone_dng::Slice<antitone_dng::Opcode> lists[3];
    AntitoneDngLinearTags linear_tags;
};

namespace antitone_dng {

// Own all numbers referenced by the completed view independently of the SDK.
struct SensorStorage {
    AntitoneDngSensor view{};
    ProfileStorage profile_storage;
    std::vector<double> black, white, delta_h, delta_v;
    std::vector<uint16_t> table;
    std::vector<Opcode> lists[3];
    std::vector<std::vector<float>> maps;
    std::vector<std::vector<Point>> points;
    std::vector<std::vector<Rect>> rectangles;

    // The negative rounds black levels and deltas for writing. Read the original
    // signed values from the SDK-validated tags, as for the IFD's base pattern.
    static void deltas(dng_stream &stream, uint64 offset, uint32 type, uint32 count,
                       std::vector<double> &values) {
        if (!count)
            return;
        stream.SetReadPosition(offset);
        values.resize(count);
        for (auto &value : values) {
            value = stream.TagValue_real64(type);
            require(std::isfinite(value), "Invalid black level delta");
        }
    }

    static double maximum(const std::vector<double> &values, uint32 phase, uint32 period) {
        if (values.empty())
            return 0;
        double result = values.at(phase);
        for (size_t i = phase + period; i < values.size(); i += period)
            result = std::max(result, values[i]);
        return result;
    }

    void levels(dng_stream &stream, const dng_ifd &ifd, const dng_negative &negative) {
        const auto cols = ifd.fBlackLevelRepeatCols;
        const auto rows = ifd.fBlackLevelRepeatRows;
        view.repeat[0] = cols;
        view.repeat[1] = rows;
        deltas(stream, ifd.fBlackLevelDeltaHOffset, ifd.fBlackLevelDeltaHType,
               ifd.fBlackLevelDeltaHCount, delta_h);
        deltas(stream, ifd.fBlackLevelDeltaVOffset, ifd.fBlackLevelDeltaVType,
               ifd.fBlackLevelDeltaVCount, delta_v);
        for (uint32 p = 0; p < ifd.fSamplesPerPixel; ++p) {
            const double level = ifd.fWhiteLevel[p];
            require(level > 0 && level <= 65535, "Invalid sensor white level");
            white.push_back(level);
        }
        // Horizontal and vertical extrema combine only within the same tile phase.
        for (uint32 y = 0; y < rows; ++y) {
            const auto v = maximum(delta_v, y, rows);
            for (uint32 x = 0; x < cols; ++x) {
                const auto h = maximum(delta_h, x, cols);
                for (uint32 p = 0; p < ifd.fSamplesPerPixel; ++p) {
                    const double level = ifd.fBlackLevel[y][x][p];
                    require(level >= 0 && level < white[p] && level + h + v < white[p],
                            "Invalid sensor black level or deltas");
                    black.push_back(level);
                }
            }
        }
        if (ifd.fLinearizationTableCount) {
            const auto &block = negative.GetLinearizationInfo()->fLinearizationTable;
            const auto *values = block->Buffer_uint16();
            table.assign(values, values + ifd.fLinearizationTableCount);
        }
        view.black = Slice<double>::of(black);
        view.white = Slice<double>::of(white);
        view.delta_h = Slice<double>::of(delta_h);
        view.delta_v = Slice<double>::of(delta_v);
        view.table = Slice<uint16_t>::of(table);
    }

    void bad_pixels(dng_host &host, const dng_opcode &opcode, const AntitoneDngView &image,
                    Opcode &out) {
        // The SDK exposes its parsed (and sorted) defect list only through PutData.
        dng_memory_stream data(host.Allocator());
        opcode.PutData(data);
        data.Flush();
        data.SetReadPosition(0);
        const auto bytes = data.Get_uint32();
        out.phase = data.Get_uint32();
        const auto point_count = data.Get_uint32();
        const auto rect_count = data.Get_uint32();
        require(out.phase < 4 && bytes == 12 + uint64(point_count) * 8 + uint64(rect_count) * 16,
                "Invalid bad-pixel list");
        auto &sites = points.emplace_back();
        for (uint32 i = 0; i < point_count; ++i) {
            if (i % 1024 == 0)
                host.SniffForAbort();
            const auto y = data.Get_uint32(), x = data.Get_uint32();
            require(x < image.raw_width && y < image.raw_height, "Bad pixel outside sensor");
            sites.push_back({x, y});
        }
        auto &areas = rectangles.emplace_back();
        for (uint32 i = 0; i < rect_count; ++i) {
            if (i % 1024 == 0)
                host.SniffForAbort();
            const auto t = data.Get_uint32(), l = data.Get_uint32();
            const auto b = data.Get_uint32(), r = data.Get_uint32();
            require(l < r && t < b && r <= image.raw_width && b <= image.raw_height,
                    "Bad-pixel rectangle outside sensor");
            areas.push_back({l, t, r, b});
        }
        out.points = Slice<Point>::of(sites);
        out.rectangles = Slice<Rect>::of(areas);
    }

    static Warp warp(const dng_opcode &opcode) {
        const auto &params = dynamic_cast<const dng_opcode_WarpRectilinear &>(opcode).Params();
        require(params.fPlanes == 1 || params.fPlanes == 3, "Invalid warp plane count");
        Warp result{{}, {params.fCenter.h, params.fCenter.v}};
        for (double value : result.center)
            require(value >= 0 && value <= 1, "Invalid warp center");
        for (uint32 p = 0; p < 3; ++p) {
            const uint32 plane = params.fPlanes == 1 ? 0 : p;
            auto &coefficients = result.coefficients[p];
            for (uint32 j = 0; j < 4; ++j)
                coefficients[j] = params.fRadParams.fData[plane][2 * j];
            coefficients[4] = params.fTanParams[plane][0];
            coefficients[5] = params.fTanParams[plane][1];
            for (double value : coefficients)
                require(std::isfinite(value), "Nonfinite warp coefficient");
        }
        return result;
    }
};

inline bool gain_map(dng_host &host, const dng_opcode_GainMap &gain, const dng_rect &bounds,
                     uint32 planes, SensorStorage &sensor, Opcode &out) {
    const auto &spec = gain.AreaSpec();
    const auto &map = gain.GainMap();
    auto area = spec.Area().IsEmpty() ? bounds : spec.Area();
    // Preserve in-bounds declarations. For overhang the SDK intersects the raster
    // and advances the first site to the original pitch phase, not simply zero.
    if (area.l < 0 || area.t < 0 || area.r > bounds.r || area.b > bounds.b)
        area = spec.Overlap(bounds);
    const bool intersects = area.NotEmpty() && spec.Plane() < planes;
    const auto size = map.Points();
    std::vector<float> *values = nullptr;
    if (intersects) {
        values = &sensor.maps.emplace_back();
        values->reserve(size_t(size.h) * size.v * map.Planes());
    }
    for (int32 y = 0; y < size.v; ++y) {
        host.SniffForAbort();
        for (int32 x = 0; x < size.h; ++x) {
            for (uint32 p = 0; p < map.Planes(); ++p) {
                const auto value = map.Entry(y, x, p);
                require(std::isfinite(value) && value > 0, "Invalid gain map range");
                if (values)
                    values->push_back(value);
            }
        }
    }
    if (values) {
        out.gain = {{uint32(area.l), uint32(area.t), uint32(area.r), uint32(area.b)},
                    {spec.ColPitch(), spec.RowPitch()},
                    spec.Plane(),
                    std::min(spec.Planes(), planes - spec.Plane()),
                    {uint32(size.h), uint32(size.v)},
                    map.Planes(),
                    {map.Spacing().h, map.Spacing().v},
                    {map.Origin().h, map.Origin().v},
                    Slice<float>::of(*values)};
    }
    return intersects;
}

inline void copy_samples(dng_host &host, const dng_image &image,
                         const AntitoneDngOptions &options) {
    require(image.PixelType() == ttShort || image.PixelType() == ttByte,
            "Unexpected original sample representation");
    const size_t stride = size_t(image.Width()) * image.Planes();
    require(options.sample_context && options.allocate_samples, "Missing sample destination");
    auto *samples = options.allocate_samples(
        options.sample_context, size_t(image.Width()) * image.Height(), image.Planes());
    require(samples, "Cannot allocate original sensor samples");
    // Get widens ttByte to ttShort without rescaling. Copy bounded strips directly
    // to the Rust allocation, which remains unpublished on cancellation or failure.
    for (uint32 y = 0; y < image.Height(); y += 128) {
        host.SniffForAbort();
        dng_rect strip(y, 0, std::min(y + 128, image.Height()), image.Width());
        dng_pixel_buffer buffer(strip, 0, image.Planes(), ttShort, pcInterleaved,
                                samples + y * stride);
        image.Get(buffer);
    }
}

} // namespace antitone_dng
