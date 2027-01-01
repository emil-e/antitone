#include "dng_bridge.h"
#include "logging.h"
#include "dng_metadata.h"
#include "dng_sensor.h"

#include "dng_abort_sniffer.h"
#include "dng_auto_ptr.h"
#include "dng_exceptions.h"
#include "dng_file_stream.h"
#include "dng_host.h"
#include "dng_gain_map.h"
#include "dng_ifd.h"
#include "dng_image.h"
#include "dng_info.h"
#include "dng_memory_stream.h"
#include "dng_negative.h"
#include "dng_opcode_list.h"
#include "dng_opcodes.h"
#include "dng_shared.h"
#include "dng_tag_types.h"
#include "dng_tag_values.h"
#include "dng_xmp_sdk.h"

#include <array>
#include <cstdio>
#include <cstring>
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
              "This decoder is pinned to DNG SDK 1.7.1 build 2768");

using antitone_dng::require;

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

public:
    explicit Sniffer(const AntitoneDngOptions &value) : options(value) {}

    bool ThreadSafe() const override {
        return true;
    }

    void Sniff() override {
        if (options.cancelled(options.cancel_context)) {
            ThrowUserCanceled();
        }
    }
};

// Metadata views borrow this storage only until the caller copies them.
// Stage 1 samples are written directly to the caller's separate allocation.
struct Storage {
    AntitoneDngView view{};
    antitone_dng::SensorStorage sensor;
    std::vector<uint8> preview, icc;
};

uint32 integral(const dng_urational &value) {
    require(value.d && value.n % value.d == 0, "Fractional DNG crop or scale is unsupported");
    return value.n / value.d;
}

void admit_bayer(const dng_ifd &ifd) {
    require(ifd.fCFALayout == 1 && ifd.fCFARepeatPatternRows == 2 && ifd.fCFARepeatPatternCols == 2,
            "Expected a rectangular 2x2 Bayer mosaic");
    require(ifd.fCFAPlaneColor[0] == 0 && ifd.fCFAPlaneColor[1] == 1 && ifd.fCFAPlaneColor[2] == 2,
            "Expected RGB CFA plane order");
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

void admit(const dng_ifd &ifd, dng_negative &negative, uint32 max_pixels, AntitoneDngView &v) {
    require(ifd.fImageWidth >= 8 && ifd.fImageLength >= 8 &&
                uint64_t(ifd.fImageWidth) * ifd.fImageLength <= max_pixels,
            "DNG sensor exceeds the caller's pixel bound or is too small");
    const bool bayer = ifd.fPhotometricInterpretation == piCFA && ifd.fSamplesPerPixel == 1;
    const bool linear_rgb =
        ifd.fPhotometricInterpretation == piLinearRaw && ifd.fSamplesPerPixel == 3;
    require((bayer || linear_rgb) && negative.ColorChannels() == 3 &&
                (ifd.fCompression == ccUncompressed || ifd.fCompression == ccJPEG),
            "Expected Bayer or three-plane LinearRaw, uncompressed or lossless JPEG");
    for (uint32 plane = 0; plane < ifd.fSamplesPerPixel; ++plane) {
        require(ifd.fSampleFormat[plane] == sfUnsignedInteger && ifd.fBitsPerSample[plane] >= 8 &&
                    ifd.fBitsPerSample[plane] <= 16,
                "Expected unsigned 8-16 bit samples");
    }
    if (bayer) {
        admit_bayer(ifd);
    }
    require(integral(ifd.fDefaultScaleH) == 1 && integral(ifd.fDefaultScaleV) == 1,
            "Expected square native-resolution pixels");
    require(ifd.fDefaultUserCropT.As_real64() == 0 && ifd.fDefaultUserCropL.As_real64() == 0 &&
                ifd.fDefaultUserCropB.As_real64() == 1 && ifd.fDefaultUserCropR.As_real64() == 1,
            "DefaultUserCrop is unsupported");

    auto &capture = v.capture;
    capture.bits_per_sample = ifd.fBitsPerSample[0];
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

void read_opcodes(dng_host &host, dng_negative &negative, uint32 planes, Storage &storage) {
    std::array<dng_opcode_list *, 3> lists{&negative.OpcodeList1(), &negative.OpcodeList2(),
                                           &negative.OpcodeList3()};
    auto &sensor = storage.sensor;
    const auto &v = storage.view;
    for (uint32 stage = 0; stage < 3; ++stage) {
        auto &list = *lists[stage];
        require(list.Count() <= 64, "DNG opcode count exceeds the supported bound");
        for (uint32 i = 0; i < list.Count(); ++i) {
            host.SniffForAbort();
            auto &opcode = list.Entry(i);
            const auto id = opcode.OpcodeID();
            const bool supported =
                opcode.MinVersion() <= dngVersion_Current &&
                ((id == dngOpcode_GainMap && stage < 2) ||
                 ((id == dngOpcode_FixBadPixelsConstant || id == dngOpcode_FixBadPixelsList) &&
                  stage == 0 && planes == 1) ||
                 (id == dngOpcode_WarpRectilinear && stage == 2));
            if (!supported) {
                if (!opcode.Optional()) {
                    throw std::runtime_error("Unsupported required DNG opcode " +
                                             std::to_string(id) + " in list " +
                                             std::to_string(stage + 1) + "; no fallback");
                }
                continue;
            }

            require((opcode.Flags() & ~uint32(3)) == 0, "Unknown opcode flags");
            antitone_dng::Opcode parameters{};
            parameters.id = id;
            if (id == dngOpcode_GainMap) {
                const auto &gain = dynamic_cast<const dng_opcode_GainMap &>(opcode);
                const auto bounds =
                    stage == 0 ? dng_rect(v.raw_height, v.raw_width) : dng_rect(v.height, v.width);
                if (!antitone_dng::gain_map(host, gain, bounds, planes, sensor, parameters))
                    continue;
            } else if (id == dngOpcode_FixBadPixelsConstant) {
                // The SDK casts the marker to u16 and masks the phase without
                // validating their ranges. Reject truncation/phase reinterpretation.
                dng_memory_stream data(host.Allocator());
                opcode.PutData(data);
                data.Flush();
                data.SetReadPosition(0);
                require(data.Length() == 12 && data.Get_uint32() == 8,
                        "Invalid bad-pixel parameters");
                parameters.marker = data.Get_uint32();
                parameters.phase = data.Get_uint32();
                require(parameters.marker <= 65535 && parameters.phase < 4,
                        "Invalid bad-pixel marker or Bayer phase");
            } else if (id == dngOpcode_FixBadPixelsList) {
                sensor.bad_pixels(host, opcode, v, parameters);
            } else {
                parameters.warp = sensor.warp(opcode);
            }
            sensor.lists[stage].push_back(parameters);
        }
        sensor.view.lists[stage] =
            antitone_dng::Slice<antitone_dng::Opcode>::of(sensor.lists[stage]);
    }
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

std::unique_ptr<Storage> read(Operation operation, const char *path,
                              const AntitoneDngOptions &options) {
    Sniffer sniffer(options);
    sniffer.Sniff();
    auto &global = runtime();
    std::lock_guard<std::mutex> lock(global.jobs);
    sniffer.Sniff();
    auto source = std::make_unique<Storage>();
    dng_host host(nullptr, &sniffer);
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

    // PostParse can synthesize a white point for output-referred input.
    const auto as_shot_white_xy = info.fShared->fAsShotWhiteXY;
    info.PostParse(host);
    require(info.IsValidDNG() && info.fMainIndex >= 0 && size_t(info.fMainIndex) < info.fIFD.size(),
            "Invalid DNG");
    require(info.fMaskIndex < 0 && info.fDepthIndex < 0 && info.fEnhancedIndex < 0 &&
                info.fGainMapIndex < 0,
            "Auxiliary DNG images are unsupported");
    AutoPtr<dng_negative> negative(host.Make_dng_negative());
    negative->Parse(host, stream, info);
    negative->PostParse(host, stream, info);
    const auto &ifd = *info.fIFD[info.fMainIndex];
    admit(ifd, *negative.Get(), options.max_pixels, source->view);
    // Parse transfers the EXIF owner from dng_info to the negative.
    const auto &exif = *negative->GetExif();
    const auto model = (exif.fModel.NotEmpty() ? exif.fModel : negative->ModelName()).Get();
    std::snprintf(capture.make, sizeof capture.make, "%s", exif.fMake.Get());
    std::snprintf(capture.model, sizeof capture.model, "%s", model + std::strspn(model, " \t"));
    auto &sensor = source->sensor;
    sensor.levels(stream, ifd, *negative.Get());
    // PostParse bounds the fraction to [0.5, 1]; the negative rounds it to hundredths.
    sensor.view.linear_response_limit = info.fShared->fLinearResponseLimit.As_real64();
    sensor.view.profile = sensor.profile_storage.profile(
        *negative.Get(), info.fShared->fAsShotNeutral, as_shot_white_xy);

    if (operation == Operation::Decode) {
        // ReadStage1Image reads the opcode lists too, without applying them.
        negative->ReadStage1Image(host, stream, info);
        const auto &image = *negative->Stage1Image();
        require(image.Planes() == ifd.fSamplesPerPixel &&
                    image.Bounds() == dng_rect(source->view.raw_height, source->view.raw_width),
                "Unexpected original capture image");
    } else {
        negative->ReadOpcodeLists(host, stream, info);
    }
    read_opcodes(host, *negative.Get(), ifd.fSamplesPerPixel, *source);
    if (operation == Operation::Decode)
        antitone_dng::copy_samples(host, *negative->Stage1Image(), options);
    sensor.view.linear_tags = info.linear_tags(stream, source->icc);
    sniffer.Sniff();
    source->view.sensor = &sensor.view;
    return source;
}
} // namespace

extern "C" int antitone_dng_read(Operation operation, const char *path,
                                 const AntitoneDngOptions *options, void **owner,
                                 AntitoneDngView *view, char *error, size_t error_size) {
    const char *names[] = {"capture_time", "preview", "inspect_sensor", "decode"};
    antitone::NativeLog diagnostic("dng", names[static_cast<unsigned>(operation)]);
    if (owner) {
        *owner = nullptr;
    }
    if (view) {
        *view = {};
    }
    try {
        require(path && options && options->cancelled && owner && view,
                "Invalid DNG adapter arguments");
        auto source = read(operation, path, *options);
        *view = source->view;
        *owner = source.release();
        diagnostic.complete();
        return 0;
    } catch (const dng_exception &exception) {
        const bool cancelled = exception.ErrorCode() == dng_error_user_canceled;
        if (error && error_size) {
            std::snprintf(error, error_size, "%s (SDK code %u)",
                          cancelled ? "DNG read cancelled" : "DNG SDK rejected input",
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
            std::snprintf(error, error_size, "Unknown DNG read failure");
        }
        return 2;
    }
}

extern "C" void antitone_dng_close(void *owner) {
    delete static_cast<Storage *>(owner);
}
