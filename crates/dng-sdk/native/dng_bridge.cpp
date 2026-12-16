#include "dng_bridge.h"
#include "logging.h"
#include "dng_execution.h"
#include "dng_highlights.h"
#include "dng_metadata.h"

#include "dng_abort_sniffer.h"
#include "dng_area_task.h"
#include "dng_auto_ptr.h"
#include "dng_camera_profile.h"
#include "dng_color_spec.h"
#include "dng_exceptions.h"
#include "dng_file_stream.h"
#include "dng_filter_task.h"
#include "dng_host.h"
#include "dng_gain_map.h"
#include "dng_ifd.h"
#include "dng_image.h"
#include "dng_info.h"
#include "dng_linearization_info.h"
#include "dng_memory.h"
#include "dng_memory_stream.h"
#include "dng_negative.h"
#include "dng_opcode_list.h"
#include "dng_opcodes.h"
#include "dng_pixel_buffer.h"
#include "dng_shared.h"
#include "dng_tag_types.h"
#include "dng_tag_values.h"
#include "dng_xmp_sdk.h"
#include "dng_xy_coord.h"
#include "dng_utils.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <vector>
#if defined(_WIN32)
#include <windows.h>
#endif

namespace {
static_assert(kDNGSDK_MajorVersion == 1 && kDNGSDK_MinorVersion == 7 && kDNGSDK_DotVersion == 1 &&
                  kDNGSDK_BuildVersion == 2768,
              "This adapter's interpretation is pinned to DNG SDK 1.7.1 build 2768");

using Clock = std::chrono::steady_clock;
constexpr double kMaximumCameraValue = 256.;

double elapsed(Clock::time_point start) {
    return std::chrono::duration<double>(Clock::now() - start).count();
}

void require(bool condition, const char *message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

struct Runtime {
    std::mutex jobs;

    Runtime() {
        dng_xmp_sdk::InitializeSDK();
    }

    ~Runtime() {
        dng_xmp_sdk::TerminateSDK();
    }
};

Runtime &runtime() {
    static Runtime value;
    return value;
}

class Sniffer final : public dng_abort_sniffer {
    const AntitoneDngOptions &options;
    antitone_dng::Execution &execution;

public:
    Sniffer(const AntitoneDngOptions &value, antitone_dng::Execution &workers)
        : options(value), execution(workers) {}

    bool ThreadSafe() const override {
        return true;
    }

    void Sniff() override {
        if (execution.aborted() ||
            (options.cancelled && options.cancelled(options.cancel_context))) {
            ThrowUserCanceled();
        }
    }
};

struct Source {
    AntitoneDngView view{};
    std::vector<float> rgb;
    std::vector<uint8> preview, icc;
    bool is_bayer = false;
    double highlight_scale = 1.;

    uint32 capture_planes() const {
        return is_bayer ? 1 : 3;
    }

    void finish() {
        view.rgb = rgb.data();
        view.retained_bytes = sizeof(Source) + rgb.capacity() * sizeof(float);
    }
};

// Integer input still uses the SDK linearizer, avoiding intermediate u16 rounding.
class FloatNegative final : public dng_negative {
    Source &source;
    antitone_dng::Execution &execution;

public:
    FloatNegative(dng_host &host, Source &value, antitone_dng::Execution &workers)
        : dng_negative(host), source(value), execution(workers) {
        Initialize();
    }

protected:
    void DoBuildStage2(dng_host &host) override {
        auto &info = *fLinearizationInfo.Get();
        fStage2Image.Reset(
            host.Make_dng_image(info.fActiveArea.Size(), source.capture_planes(), ttFloat));
        info.Linearize(host, *this, *fStage1Image.Get(), *fStage2Image.Get());
    }

    void DoBuildStage3(dng_host &host, int32 plane, dng_matrix *transforms) override {
        dng_negative::DoBuildStage3(host, plane, transforms);
        // In LinearRaw, the RGB values may already be reconstructed or merged;
        // normalized white is not evidence that individual photosites clipped.
        if (source.is_bayer) {
            source.highlight_scale = antitone_dng::repair_highlights(
                host, *fStage3Image.Get(), execution, source.view.as_shot_wb, source.view.wb,
                OpcodeList3(), kMaximumCameraValue);
        }
    }
};

template <typename T> std::vector<T> pixels(const dng_image &image, uint32 type) {
    require(image.PixelType() == type, "Unexpected SDK image representation");
    const size_t count = size_t(image.Width()) * image.Height() * image.Planes();
    std::vector<T> values(count);
    dng_pixel_buffer buffer(image.Bounds(), 0, image.Planes(), type, pcInterleaved, values.data());
    image.Get(buffer);
    return values;
}

class Host final : public dng_host {
    Source &source;
    antitone_dng::Execution &execution;
    uint32 stage = 0;

    void validate_image(const dng_image &image) {
        const auto &v = source.view;
        if (stage == 1) {
            const bool integer =
                image.PixelType() == ttShort || (!source.is_bayer && image.PixelType() == ttByte);
            require(integer && image.Planes() == source.capture_planes() &&
                        image.Bounds() == dng_rect(v.raw_height, v.raw_width),
                    "Opcode changed original sensor geometry");
            return;
        }
        const uint32 planes = stage == 2 ? source.capture_planes() : 3;
        require(image.Width() == v.width && image.Height() == v.height && image.Planes() == planes,
                "Opcode changed the admitted image layout");
        const auto values = pixels<float>(image, ttFloat);
        for (uint32 y = 0; y < v.height; ++y) {
            SniffForAbort();
            for (uint32 x = 0; x < v.width; ++x) {
                const size_t i = size_t(y) * v.width + x;
                for (uint32 p = 0; p < planes; ++p) {
                    const float value = values[i * planes + p];
                    require(std::isfinite(value) && value >= 0 && value <= 1,
                            "SDK output outside the admitted normalized camera range");
                }
            }
        }
    }

    void perform_sdk(dng_area_task &task, const dng_rect &area, dng_area_task_progress *progress) {
        // Only the admitted warp is parallelized here. Its thread-indexed SDK tile
        // buffers and immutable parameters support disjoint, tile-aligned stripes.
        if (stage != 3 || progress) {
            dng_host::PerformAreaTask(task, area, progress);
            source.view.sdk_workers = std::max(source.view.sdk_workers, uint32(1));
            return;
        }
        require(std::strcmp(task.Name(), "dng_filter_warp") == 0 &&
                    area == dng_rect(source.view.height, source.view.width),
                "Unrecognized SDK parallel warp task");
        const auto tile = task.FindTileSize(area);
        const uint32 tile_rows = (area.H() + tile.v - 1) / tile.v;
        const uint64 pixels = uint64(area.W()) * area.H();
        const uint32 useful =
            uint32(std::max<uint64>(1, pixels / std::max(uint32(1), task.MinTaskArea())));
        auto *filter = dynamic_cast<dng_filter_task *>(&task);
        require(filter, "Unexpected SDK warp filter");
        const uint64 tile_bytes =
            uint64(ComputeBufferSize(ttFloat, filter->SrcTileSize(tile), 3, padSIMDBytes)) +
            ComputeBufferSize(ttFloat, tile, 3, padSIMDBytes);
        const uint32 workers = antitone_dng::Execution::scratch_workers(
            std::min({execution.threads(), task.MaxThreads(), tile_rows, useful}), tile_bytes);
        source.view.warp_tile_scratch_bytes =
            std::max(source.view.warp_tile_scratch_bytes, tile_bytes * workers);
        require(workers > 0, "SDK warp has no available worker");
        source.view.sdk_workers = std::max(source.view.sdk_workers, workers);
        if (workers == 1) {
            dng_host::PerformAreaTask(task, area, progress);
            return;
        }
        task.Start(workers, area, tile, &Allocator(), Sniffer());
        try {
            execution.run(workers, [&](uint32 index) {
                const int32 top = area.t + int32(uint64(tile_rows) * index / workers) * tile.v;
                const int32 bottom = std::min(
                    area.b, area.t + int32(uint64(tile_rows) * (index + 1) / workers) * tile.v);
                task.ProcessOnThread(index, dng_rect(top, area.l, bottom, area.r), tile, Sniffer(),
                                     nullptr);
            });
        } catch (...) {
            // Match the SDK serial lifecycle, but only after every worker joined.
            task.Finish(workers);
            throw;
        }
        task.Finish(workers);
    }

public:
    Host(class Sniffer &sniffer, Source &value, antitone_dng::Execution &workers)
        : dng_host(nullptr, &sniffer), source(value), execution(workers) {}

    uint32 PerformAreaTaskThreads() override {
        return execution.threads();
    }

    dng_negative *Make_dng_negative() override {
        return new FloatNegative(*this, source, execution);
    }

    void validate_stage2(const dng_image &image) {
        stage = 2;
        validate_image(image);
    }

    void ApplyOpcodeList(dng_opcode_list &list, dng_negative &negative,
                         AutoPtr<dng_image> &image) override {
        stage = &list == &negative.OpcodeList1() ? 1 : &list == &negative.OpcodeList2() ? 2 : 3;
        // Unsupported entries have already been removed/rejected. In particular, no
        // WarpRectilinear2 is admitted, so its conditional fallback skip rule cannot arise.
        for (uint32 i = 0; i < list.Count(); ++i) {
            SniffForAbort();
            auto &opcode = list.Entry(i);
            if (opcode.AboutToApply(*this, negative, image->Bounds(), image->Planes())) {
                opcode.Apply(*this, negative, image);
                validate_image(*image.Get());
                ++source.view.applied[stage - 1];
            } else {
                ++source.view.skipped[stage - 1];
            }
        }
    }

    void PerformAreaTask(dng_area_task &task, const dng_rect &area,
                         dng_area_task_progress *progress = nullptr) override {
        const auto start = Clock::now();
        perform_sdk(task, area, progress);
        const auto sdk_seconds = elapsed(start);
        source.view.sdk_area_seconds += sdk_seconds;
        if (stage == 3) {
            source.view.warp_sdk_seconds += sdk_seconds;
        }
    }
};

uint32 integral(const dng_urational &value) {
    require(value.d && value.n % value.d == 0,
            "Fractional crop/scale is outside the prototype domain");
    return value.n / value.d;
}

void admit_bayer(const dng_ifd &ifd) {
    require(ifd.fCFALayout == 1 && ifd.fCFARepeatPatternRows == 2 && ifd.fCFARepeatPatternCols == 2,
            "SDK developer requires a rectangular 2x2 Bayer mosaic");
    require(ifd.fCFAPlaneColor[0] == 0 && ifd.fCFAPlaneColor[1] == 1 && ifd.fCFAPlaneColor[2] == 2,
            "Prototype requires RGB CFA plane order");
    std::array<uint32, 3> counts{};
    uint32 red = 4, blue = 4;
    for (uint32 i = 0; i < 4; ++i) {
        const uint32 color = ifd.fCFAPattern[i / 2][i % 2];
        require(color < 3, "Unsupported CFA color");
        ++counts[color];
        if (color == 0) {
            red = i;
        }
        if (color == 2) {
            blue = i;
        }
    }
    require(counts == std::array<uint32, 3>{1, 2, 1} && (red ^ blue) == 3,
            "Unsupported Bayer pattern");
}

void admit(const dng_ifd &ifd, dng_negative &negative, const AntitoneDngOptions &options,
           Source &source) {
    require(options.max_pixels > 0 && options.max_pixels <= std::numeric_limits<uint32_t>::max(),
            "Supply a positive pixel bound no greater than u32::MAX");
    require(ifd.fImageWidth >= 8 && ifd.fImageLength >= 8 &&
                uint64_t(ifd.fImageWidth) * ifd.fImageLength <= options.max_pixels,
            "DNG sensor exceeds the caller's pixel bound or is too small");
    const bool bayer = ifd.fPhotometricInterpretation == piCFA && ifd.fSamplesPerPixel == 1;
    const bool linear_rgb =
        ifd.fPhotometricInterpretation == piLinearRaw && ifd.fSamplesPerPixel == 3;
    require((bayer || linear_rgb) && negative.ColorChannels() == 3 &&
                (ifd.fCompression == ccUncompressed || ifd.fCompression == ccJPEG),
            "SDK developer requires Bayer or three-plane LinearRaw, uncompressed or lossless JPEG");
    for (uint32 plane = 0; plane < ifd.fSamplesPerPixel; ++plane) {
        require(ifd.fSampleFormat[plane] == sfUnsignedInteger && ifd.fBitsPerSample[plane] >= 8 &&
                    ifd.fBitsPerSample[plane] <= 16,
                "SDK developer requires unsigned 8-16 bit samples");
    }
    if (bayer) {
        admit_bayer(ifd);
        require(!ifd.fLinearizationTableCount, "Linearization tables require LinearRaw");
    }
    source.is_bayer = bayer;
    require(ifd.fBlackLevelRepeatRows >= 1 && ifd.fBlackLevelRepeatRows <= 2 &&
                ifd.fBlackLevelRepeatCols >= 1 && ifd.fBlackLevelRepeatCols <= 2 &&
                !ifd.fBlackLevelDeltaHCount && !ifd.fBlackLevelDeltaVCount,
            "SDK developer requires uniform black with no deltas");
    for (uint32 plane = 0; plane < ifd.fSamplesPerPixel; ++plane) {
        require(ifd.fWhiteLevel[plane] == ifd.fWhiteLevel[0],
                "SDK developer requires a common white level");
        for (uint32 y = 0; y < ifd.fBlackLevelRepeatRows; ++y) {
            for (uint32 x = 0; x < ifd.fBlackLevelRepeatCols; ++x) {
                require(ifd.fBlackLevel[y][x][plane] == ifd.fBlackLevel[0][0][0],
                        "Non-uniform black pattern is outside the supported SDK domain");
            }
        }
    }
    require(integral(ifd.fDefaultScaleH) == 1 && integral(ifd.fDefaultScaleV) == 1,
            "Prototype requires square native-resolution pixels");
    require(ifd.fDefaultUserCropT.As_real64() == 0 && ifd.fDefaultUserCropL.As_real64() == 0 &&
                ifd.fDefaultUserCropB.As_real64() == 1 && ifd.fDefaultUserCropR.As_real64() == 1,
            "DefaultUserCrop is outside the prototype domain");
    const double black = ifd.fBlackLevel[0][0][0];
    const double white = ifd.fWhiteLevel[0];
    require(std::isfinite(black) && std::isfinite(white) && black >= 0 && black < white &&
                white <= 65535,
            "Invalid original capture limits");

    auto &v = source.view;
    auto &capture = v.capture;
    capture.bits_per_sample = ifd.fBitsPerSample[0];
    capture.black = black;
    capture.white = white;
    if (bayer) {
        for (uint32 i = 0; i < 4; ++i)
            capture.cfa[i] = ifd.fCFAPattern[i / 2][i % 2];
    }

    const auto area = ifd.fActiveArea;
    require(area.l >= 0 && area.t >= 0 && area.r <= int64_t(ifd.fImageWidth) &&
                area.b <= int64_t(ifd.fImageLength) && area.W() >= 8 && area.H() >= 8,
            "Invalid active area");
    v.raw_width = ifd.fImageWidth;
    v.raw_height = ifd.fImageLength;
    v.width = area.W();
    v.height = area.H();
    v.active_left = area.l;
    v.active_top = area.t;
    v.crop_left = integral(ifd.fDefaultCropOriginH);
    v.crop_top = integral(ifd.fDefaultCropOriginV);
    v.crop_width = integral(ifd.fDefaultCropSizeH);
    v.crop_height = integral(ifd.fDefaultCropSizeV);
    require(v.crop_width && v.crop_height && uint64_t(v.crop_left) + v.crop_width <= v.width &&
                uint64_t(v.crop_top) + v.crop_height <= v.height,
            "Invalid default crop");
    v.orientation = negative.BaseOrientation().GetTIFF();
    require(v.orientation >= 1 && v.orientation <= 8, "Invalid orientation");
}

void admit_opcodes(Host &host, dng_negative &negative, Source &source) {
    std::array<dng_opcode_list *, 3> lists{&negative.OpcodeList1(), &negative.OpcodeList2(),
                                           &negative.OpcodeList3()};
    for (uint32 stage = 0; stage < 3; ++stage) {
        auto &list = *lists[stage];
        require(list.Count() <= 64, "Opcode count exceeds prototype bound");
        for (uint32 i = list.Count(); i > 0; --i) {
            auto &opcode = list.Entry(i - 1);
            const auto id = opcode.OpcodeID();
            const bool supported =
                opcode.MinVersion() <= dngVersion_Current &&
                ((id == dngOpcode_GainMap && stage < 2) ||
                 (id == dngOpcode_FixBadPixelsConstant && stage == 0 && source.is_bayer) ||
                 (id == dngOpcode_WarpRectilinear && stage == 2));
            if (!supported) {
                if (!opcode.Optional()) {
                    throw std::runtime_error("Unsupported required DNG opcode " +
                                             std::to_string(opcode.OpcodeID()) + " in list " +
                                             std::to_string(stage + 1) + "; no fallback");
                }
                list.Remove(i - 1);
                ++source.view.skipped[stage];
            } else {
                require((opcode.Flags() & ~uint32(3)) == 0, "Unknown opcode flags");
                if (id == dngOpcode_GainMap) {
                    const auto *gain = dynamic_cast<const dng_opcode_GainMap *>(&opcode);
                    require(gain, "Unexpected GainMap implementation");
                    const auto &map = gain->GainMap();
                    for (uint32 y = 0; y < uint32(map.Points().v); ++y) {
                        host.SniffForAbort();
                        for (uint32 x = 0; x < uint32(map.Points().h); ++x) {
                            for (uint32 p = 0; p < map.Planes(); ++p) {
                                const double value = map.Entry(y, x, p);
                                require(std::isfinite(value) && value > 0,
                                        "Invalid gain map range");
                            }
                        }
                    }
                } else if (id == dngOpcode_FixBadPixelsConstant) {
                    // The SDK casts the marker to u16 and masks the phase without
                    // validating their ranges. Reject truncation/phase reinterpretation.
                    dng_memory_stream data(host.Allocator());
                    opcode.PutData(data);
                    data.Flush();
                    data.SetReadPosition(0);
                    require(data.Length() == 12 && data.Get_uint32() == 8,
                            "Invalid bad-pixel parameters");
                    const uint32 marker = data.Get_uint32();
                    const uint32 phase = data.Get_uint32();
                    require(marker <= 65535 && phase < 4,
                            "Invalid bad-pixel marker or Bayer phase");
                }
            }
        }
    }
}

void color_basis(dng_negative &negative, const dng_vector &as_shot,
                 const AntitoneDngOptions &options, Source &source) {
    auto &v = source.view;
    const bool automatic = options.wb[0] == 0 && options.wb[1] == 0 && options.wb[2] == 0;
    if (automatic) {
        require(as_shot.Count() == 3, "Prototype requires AsShotNeutral or explicit fixed WB");
    }
    if (as_shot.Count() == 3) {
        double minimum = std::numeric_limits<double>::infinity();
        for (uint32 p = 0; p < 3; ++p) {
            const double value = 1.0 / as_shot[p];
            require(std::isfinite(value) && value > 0, "Invalid as-shot camera WB");
            v.as_shot_wb[p] = value;
            minimum = std::min(minimum, value);
        }
        for (double &value : v.as_shot_wb) {
            value /= minimum;
        }
    }
    for (uint32 p = 0; p < 3; ++p) {
        // dng_negative rounds its camera neutral to six decimals. Use the parsed tag
        // for automatic selection so this additional rounding does not alter fixed gains.
        v.wb[p] = automatic ? 1.0 / as_shot[p] : options.wb[p];
        require(std::isfinite(v.wb[p]) && v.wb[p] > 0, "Invalid fixed camera WB");
    }
    const double minimum = *std::min_element(v.wb, v.wb + 3);
    dng_vector neutral(3);
    for (uint32 p = 0; p < 3; ++p) {
        v.wb[p] /= minimum;
        require(v.wb[p] <= 256, "Fixed WB exceeds prototype camera range");
        neutral[p] = 1.0 / v.wb[p];
    }
    AutoPtr<dng_color_spec> spec(negative.MakeColorSpec(dng_camera_profile_id()));
    spec->SetWhiteXY(spec->NeutralToXY(neutral));
    const auto &matrix = spec->CameraToPCS();
    require(matrix.Rows() == 3 && matrix.Cols() == 3, "Invalid camera color matrix");
    // CameraToPCS already includes chromatic adaptation/WB. Remove the explicit
    // post-opcode gains from its columns to avoid applying them a second time.
    for (uint32 row = 0; row < 3; ++row) {
        for (uint32 col = 0; col < 3; ++col) {
            const double entry = matrix[row][col] / v.wb[col];
            require(std::isfinite(entry), "Nonfinite camera color matrix");
            v.camera_to_xyz_d50[row * 3 + col] = entry;
        }
    }
    // Viewing whites use the profile's own adaptation, independently of the
    // development neutral. These matrices consume the already WB-scaled buffer.
    const auto viewing_matrix = [&](const dng_xy_coord &white, double *output) {
        spec->SetWhiteXY(white);
        const auto &view = spec->CameraToPCS();
        for (uint32 row = 0; row < 3; ++row) {
            for (uint32 col = 0; col < 3; ++col) {
                output[row * 3 + col] = view[row][col] / v.wb[col];
            }
        }
    };
    viewing_matrix(D65_xy_coord(), v.daylight_to_xyz_d50);
    if (as_shot.Count() == 3) {
        viewing_matrix(spec->NeutralToXY(as_shot), v.as_shot_to_xyz_d50);
    }
    const auto *m = v.camera_to_xyz_d50;
    const double determinant = m[0] * (m[4] * m[8] - m[5] * m[7]) -
                               m[1] * (m[3] * m[8] - m[5] * m[6]) +
                               m[2] * (m[3] * m[7] - m[4] * m[6]);
    require(std::isfinite(determinant) && std::abs(determinant) > 1e-12,
            "Singular camera color matrix");
}

#if defined(_WIN32)
// The SDK's narrow path goes through the ANSI code page on Windows, which cannot represent most
// non-ASCII names; the wide constructor keeps UTF-8 paths intact.
static std::wstring wide_path(const char *path) {
    const int length = MultiByteToWideChar(CP_UTF8, 0, path, -1, nullptr, 0);
    if (length <= 0) {
        throw std::runtime_error("Source path is not valid UTF-8");
    }
    std::wstring wide(static_cast<size_t>(length), wchar_t(0));
    MultiByteToWideChar(CP_UTF8, 0, path, -1, wide.data(), length);
    wide.resize(static_cast<size_t>(length - 1));
    return wide;
}
#endif

// One constructor per platform: the SDK needs the wide name on Windows.
static std::unique_ptr<dng_file_stream> open_source(const char *path) {
#if defined(_WIN32)
    return std::make_unique<dng_file_stream>(wide_path(path).c_str());
#else
    return std::make_unique<dng_file_stream>(path);
#endif
}

using Operation = AntitoneDngOperation;

std::unique_ptr<Source> read(Operation operation, const char *path,
                             const AntitoneDngOptions &options) {
    const auto start = Clock::now();
    require(options.threads >= 1 && options.threads <= 8,
            "SDK execution budget must be 1..8 threads");
    antitone_dng::Execution execution(options.threads);
    Sniffer sniffer(options, execution);
    sniffer.Sniff();
    auto &global = runtime();
    std::lock_guard<std::mutex> lock(global.jobs);
    sniffer.Sniff();
    auto source = std::make_unique<Source>();
    Host host(sniffer, *source, execution);
    auto stream_owner = open_source(path);
    dng_file_stream &stream = *stream_owner;
    antitone_dng::Info info;
    info.Parse(host, stream);
    auto &capture = source->view.capture;
    info.capture_time(capture);
    if (operation == Operation::CaptureTime)
        return source;
    if (operation == Operation::Preview) {
        info.preview(stream, options.preview_edge, source->view.preview, source->preview,
                     source->icc);
        return source;
    }

    const bool inspect_only = operation == Operation::Inspect;
    info.PostParse(host);
    require(info.IsValidDNG() && info.fMainIndex >= 0 && size_t(info.fMainIndex) < info.fIFD.size(),
            "Invalid DNG");
    require(info.fMaskIndex < 0 && info.fDepthIndex < 0 && info.fEnhancedIndex < 0 &&
                info.fGainMapIndex < 0,
            "Auxiliary image processing is outside the prototype domain");
    AutoPtr<dng_negative> negative(host.Make_dng_negative());
    negative->Parse(host, stream, info);
    negative->PostParse(host, stream, info);
    admit(*info.fIFD[info.fMainIndex], *negative.Get(), options, *source);
    // Parse transfers the EXIF owner from dng_info to the negative.
    const auto &exif = *negative->GetExif();
    const auto model = (exif.fModel.NotEmpty() ? exif.fModel : negative->ModelName()).Get();
    std::snprintf(capture.make, sizeof capture.make, "%s", exif.fMake.Get());
    std::snprintf(capture.model, sizeof capture.model, "%s", model + std::strspn(model, " \t"));
    color_basis(*negative.Get(), info.fShared->fAsShotNeutral, options, *source);
    // Camera development uses neither render-profile gain tables/tone curves nor
    // semantic masks. The SDK reads those masks only if explicitly requested.
    if (inspect_only) {
        negative->ReadOpcodeLists(host, stream, info);
    } else {
        negative->ReadStage1Image(host, stream, info);
        const auto &stage1 = *negative->Stage1Image();
        require(stage1.Planes() == source->capture_planes() &&
                    stage1.Bounds() == dng_rect(source->view.raw_height, source->view.raw_width),
                "Unexpected original capture image");
    }
    admit_opcodes(host, *negative.Get(), *source);
    if (inspect_only) {
        source->view.total_seconds = elapsed(start);
        source->finish();
        return source;
    }

    negative->BuildStage2Image(host);
    require(negative->Stage3BlackLevel() == 0,
            "Preserved-black development is outside the prototype");
    host.validate_stage2(*negative->Stage2Image());
    negative->BuildStage3Image(host);
    require(negative->Stage3Gain() == 1, "Unexpected SDK camera gain");
    const auto &stage3 = *negative->Stage3Image();
    require(stage3.Planes() == 3 &&
                stage3.Bounds() == dng_rect(source->view.height, source->view.width),
            "Unexpected developed camera geometry");
    source->rgb = pixels<float>(stage3, ttFloat);
    for (size_t i = 0; i < source->rgb.size(); ++i) {
        if (i % (size_t(source->view.width) * 3) == 0) {
            sniffer.Sniff();
        }
        const double value =
            double(source->rgb[i]) * source->view.wb[i % 3] / source->highlight_scale;
        require(std::isfinite(value) && value >= 0 && value <= kMaximumCameraValue,
                "Developed sample outside the prototype camera range");
        source->rgb[i] = float(value);
    }
    sniffer.Sniff();
    source->view.total_seconds = elapsed(start);
    source->finish();
    return source;
}
} // namespace

extern "C" int antitone_dng_read(Operation operation, const char *path,
                                 const AntitoneDngOptions *options, void **owner,
                                 AntitoneDngView *view, char *error, size_t error_size) {
    const char *names[] = {"inspect", "develop", "capture_time", "preview"};
    antitone::NativeLog diagnostic("dng", names[static_cast<unsigned>(operation)]);
    if (owner) {
        *owner = nullptr;
    }
    if (view) {
        *view = {};
    }
    try {
        require(path && options && owner && view, "Invalid DNG adapter arguments");
        auto source = read(operation, path, *options);
        *view = source->view;
        *owner = source.release();
        diagnostic.complete();
        return 0;
    } catch (const dng_exception &exception) {
        const bool cancelled = exception.ErrorCode() == dng_error_user_canceled;
        if (error && error_size) {
            std::snprintf(error, error_size, "%s (SDK code %u)",
                          cancelled ? "DNG development cancelled" : "DNG SDK rejected development",
                          exception.ErrorCode());
        }
        diagnostic.complete(cancelled ? 1 : 2, cancelled ? 3 : 2);
        return cancelled ? 1 : 2;
    } catch (const std::exception &exception) {
        diagnostic.complete(2, 2);
        if (error && error_size) {
            std::snprintf(error, error_size, "%s", exception.what());
        }
        return 2;
    } catch (...) {
        diagnostic.complete(2, 2);
        if (error && error_size) {
            std::snprintf(error, error_size, "Unknown DNG development failure");
        }
        return 2;
    }
}

extern "C" void antitone_dng_close(void *owner) {
    delete static_cast<Source *>(owner);
}
