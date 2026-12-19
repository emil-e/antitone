#include "raw_bridge.h"
#include "logging.h"
#include "raw-development/highlights.h"
#include "rawspeed/adapter.h"
#include <libraw/libraw.h>
#include <algorithm>
#include <array>
#include <cstdio>
#include <cmath>
#include <cstring>
#if defined(__APPLE__)
#include <malloc/malloc.h>
#elif defined(__linux__) || defined(_WIN32)
#include <malloc.h>
#endif
#include <memory>
#include <mutex>
#include <string>
#if defined(_WIN32)
#include <windows.h>
#endif

static_assert(sizeof(AntitoneRawMetadata) == 520);
static_assert(sizeof(AntitoneRawTag) == 40);
static_assert(LIBRAW_IFD_MAXCOUNT == 10); // Matches Rust's bounded callback directory table.
static_assert(sizeof(AntitoneRawView) == 72);
static_assert(sizeof(AntitoneRawThumbnail) == 32);

namespace {
// dcraw_process catches LibRaw errors and allocation failures. Unwind to our own
// bridge before any later native stage can consume an unfinished mosaic.
struct BayerFailure {
    const char *reason;
};

class PreviewRaw : public LibRaw {
    std::array<bool, LIBRAW_IFD_MAXCOUNT> oriented_ifds{};
    const AntitoneRawDemosaicer *demosaicer = nullptr;
    bool custom_demosaic = false;

    bool bayer_layout() {
        if (imgdata.idata.colors != 3 || imgdata.idata.filters <= 1000)
            return false;
        static constexpr int patterns[4][4] = {
            {0, 1, 1, 2}, {2, 1, 1, 0}, {1, 0, 2, 1}, {1, 2, 0, 1}};
        for (const auto &pattern : patterns) {
            bool matches = true;
            for (int y = 0; y < 8; ++y)
                for (int x = 0; x < 2; ++x) {
                    int color = COLOR(y, x);
                    if (color == 3)
                        color = 1;
                    matches &= color == pattern[(y & 1) * 2 + x];
                }
            if (matches)
                return true;
        }
        return false;
    }

    static void demosaic_bayer(void *owner) {
        auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(owner));
        uint8_t pattern[4];
        for (int y = 0; y < 2; ++y)
            for (int x = 0; x < 2; ++x)
                pattern[y * 2 + x] = raw.COLOR(y, x);
        const auto &sizes = raw.imgdata.sizes;
        // pre_interpolate must have merged the second green before borrowing RGBG.
        const bool merged =
            std::all_of(std::begin(pattern), std::end(pattern), [](uint8_t c) { return c <= 2; });
        if (!merged || !raw.imgdata.image)
            throw BayerFailure{"Invalid prepared Bayer image"};
        if (raw.demosaicer->run(raw.demosaicer->context, raw.imgdata.image[0], sizes.iwidth,
                                sizes.iheight, pattern) != 0)
            throw BayerFailure{"GPU Bayer demosaicing failed"};
        raw.custom_demosaic = true;
    }

public:
    std::unique_ptr<float[]> highlight_rgb;

    void scale_colors_loop(float mul[4]) override {
        // LibRaw's zero-black branch is independent per site. Keep any residual
        // channel or repeating-pattern subtraction in LibRaw.
        const auto *black = imgdata.color.cblack;
        if (std::any_of(black, black + 6, [](auto value) { return value != 0; })) {
            LibRaw::scale_colors_loop(mul);
            return;
        }
        const int64_t count = int64_t(imgdata.sizes.iwidth) * imgdata.sizes.iheight;
        auto *image = imgdata.image;
#pragma omp parallel for schedule(static)
        for (int64_t i = 0; i < count; ++i) {
            for (int c = 0; c < 4; ++c)
                image[i][c] = std::clamp(int(image[i][c] * mul[c]), 0, 65535);
        }
    }

    void convert_to_rgb_loop(float matrix[3][4]) override {
        // For raw camera output LibRaw 0.22 only fills its writer histogram here.
        // We borrow the pixels directly and never ask LibRaw to encode them.
        if (imgdata.params.output_color != 0 ||
            !libraw_internal_data.internal_output_params.raw_color)
            LibRaw::convert_to_rgb_loop(matrix);
    }

    bool used_custom_demosaic() const {
        return custom_demosaic;
    }

    int process_with_demosaic(const AntitoneRawDemosaicer *borrowed, bool libraw_reference) {
        custom_demosaic = false;

        struct Reset {
            PreviewRaw &raw;

            ~Reset() {
                raw.callbacks.interpolate_bayer_cb = nullptr;
                raw.demosaicer = nullptr;
            }
        } reset{*this};

        if (libraw_reference || !bayer_layout())
            return dcraw_process();
        if (!borrowed || !borrowed->run)
            throw BayerFailure{"Bayer development requires a GPU demosaicer"};
        demosaicer = borrowed;
        callbacks.interpolate_bayer_cb = demosaic_bayer;
        int code = dcraw_process();
        if (code == 0 && !custom_demosaic)
            throw BayerFailure{"LibRaw skipped GPU Bayer demosaicing"};
        return code;
    }

    int get_decoder_info(libraw_decoder_info_t *info) override {
        const int code = LibRaw::get_decoder_info(info);
        if (code)
            return code;
        // These codec families were added to RawSpeed after LibRaw's integration pin.
        // Its own support check and our raster validation still decide each attempt.
        static constexpr const char *modern[] = {
            "sony_ljpeg_load_raw()",           "fuji_compressed_load_raw()",
            "panasonicC6_load_raw()",          "panasonicC7_load_raw()",
            "panasonicC8_load_raw()",          "unpacked_load_raw()",
            "nikon_load_striped_packed_raw()", "nikon_load_padded_packed_raw()",
            "nikon_14bit_load_raw()"};
        if (std::any_of(std::begin(modern), std::end(modern), [&](const char *name) {
                return std::strcmp(info->decoder_name, name) == 0;
            }))
            info->decoder_flags |= LIBRAW_DECODER_TRYRAWSPEED3;
        return 0;
    }

    void prepare_unpack() {
        imgdata.rawparams.use_rawspeed = LIBRAW_RAWSPEEDV3_USE | LIBRAW_RAWSPEEDV3_FAILONUNKNOWN;
        libraw_decoder_info_t info{};
        if (get_decoder_info(&info) || !(info.decoder_flags & LIBRAW_DECODER_TRYRAWSPEED3))
            return;
        if (!_rawspeed3_handle)
            _rawspeed3_handle = rawspeed3_initdefault();
        if (!_rawspeed3_handle)
            return;
        const uint16_t *curve = nullptr;
        if (info.decoder_flags & LIBRAW_DECODER_HASCURVE)
            for (unsigned i = 0; i < 65536; ++i)
                if (imgdata.color.curve[i] != i) {
                    curve = imgdata.color.curve;
                    break;
                }
        const auto &s = imgdata.sizes;
        const auto &id = imgdata.idata;
        const uint32_t cpp = id.filters || id.colors == 1 ? 1 : id.colors;
        const AntitoneRawSpeedRequest request{s.raw_width, s.raw_height, cpp, id.filters, curve};
        antitone_rawspeed_prepare(_rawspeed3_handle, &request);
    }

    uint64_t unpack_retained_bytes() const {
        return antitone_rawspeed_retained_bytes(_rawspeed3_handle);
    }

    int rawspeed_status() const {
        return antitone_rawspeed_status(_rawspeed3_handle);
    }

    std::array<float, 3> development_black() {
        // Use LibRaw's channel pedestals, including any black it folds in from the pattern.
        // Blend has one reference per channel, not a spatially varying white map.
        // dcraw_process restores the unpacked colour record before developing.
        raw2image_start();
        adjust_bl();
        const auto &black = imgdata.color.cblack;
        return {float(black[0]), float(black[1]), float(black[2])};
    }

    void repair_highlights(int threads, const std::array<float, 3> &black) {
        const auto &d = imgdata;
        // A pre-balanced transformed RAW does not expose original sensor clipping
        // through these uniform developed ceilings.
        if (d.color.as_shot_wb_applied || !d.color.maximum)
            return;

        const auto &sensor = d.rawdata.color;
        std::array<float, 3> reference, balanced_white;
        for (unsigned c = 0; c < 3; ++c) {
            const auto white = sensor.linear_max[c];
            const float fraction = white <= 65535 && float(white) > black[c]
                                       ? (float(white) - black[c]) / float(d.color.maximum)
                                       : 1.f;
            reference[c] = 65535.f * d.color.pre_mul[c] * fraction;
            // Scale both whites so per-channel ceilings cannot redefine capture neutrality.
            balanced_white[c] = d.color.cam_mul[c] * fraction;
        }
        const antitone::HighlightBlend repair(reference, balanced_white, true);
        if (!repair.supported())
            return;
        const size_t count = size_t(d.sizes.width) * d.sizes.height;
        // A changed clipped site proves both frame admission and the need for
        // float storage. Otherwise a different, unclipped site may still change.
        bool clipped = false, changed = false;
#pragma omp parallel for schedule(static) num_threads(threads) reduction(|| : clipped, changed)
        for (int64_t i = 0; i < static_cast<int64_t>(count); ++i) {
            std::array<float, 3> pixel = {float(d.image[i][0]), float(d.image[i][1]),
                                          float(d.image[i][2])};
            if (!changed && repair.clipped(pixel)) {
                clipped = true;
                changed = repair.apply(pixel);
            }
        }
        if (!clipped)
            return;
        if (!changed) {
#pragma omp parallel for schedule(static) num_threads(threads) reduction(|| : changed)
            for (int64_t i = 0; i < static_cast<int64_t>(count); ++i) {
                std::array<float, 3> pixel = {float(d.image[i][0]), float(d.image[i][1]),
                                              float(d.image[i][2])};
                changed = changed || repair.apply(pixel);
            }
            if (!changed)
                return;
        }

        // Every component is written below; avoid a serial zero-fill first.
        highlight_rgb.reset(new float[count * 3]);
#pragma omp parallel for schedule(static) num_threads(threads)
        for (int64_t i = 0; i < static_cast<int64_t>(count); ++i) {
            std::array<float, 3> pixel = {float(d.image[i][0]), float(d.image[i][1]),
                                          float(d.image[i][2])};
            repair.apply(pixel);
            std::copy(pixel.begin(), pixel.end(), highlight_rgb.get() + i * 3);
        }
        // Continuous source replaces RGB16; repeated development still starts from rawdata.
        free_image();
    }

    void capture_orientation(int encoded_tag) {
        const auto tag = uint32_t(encoded_tag);
        const auto ifd = tag >> 20;
        if (ifd && ifd <= oriented_ifds.size() && !(tag & 0xf0000) && (tag & 0xffff) == 0x0112)
            oriented_ifds[ifd - 1] = true;
    }

    int preview_flip(INT64 offset, int declared) const {
        const auto capture = imgdata.sizes.flip;
        if (declared == 0xffff)
            return capture;
        // LibRaw also uses zero for an absent TIFF orientation, not just explicit top-left.
        const auto count =
            std::min(libraw_internal_data.identify_data.tiff_nifds, unsigned(LIBRAW_IFD_MAXCOUNT));
        for (unsigned i = 0; i < count; ++i)
            if (tiff_ifd[i].offset == offset && !oriented_ifds[i])
                return capture;
        return declared;
    }

    int preview_color_space(INT64 offset) const {
        unsigned declared = 0;
        const unsigned count =
            std::min(libraw_internal_data.identify_data.tiff_nifds, unsigned(LIBRAW_IFD_MAXCOUNT));
        for (unsigned i = 0; i < count; ++i) {
            if (tiff_ifd[i].offset != offset || !tiff_ifd[i].dng_levels.preview_colorspace)
                continue;
            const auto value = tiff_ifd[i].dng_levels.preview_colorspace;
            if (declared && declared != value)
                return 65535;
            declared = value;
        }
        // A preview IFD's declaration overrides global RAW EXIF. ICC-bearing JPEGs
        // are interpreted by the shared decoder even when this label is unknown.
        // DNG PreviewColorSpace and LibRaw use different enum values.
        if (declared == 2)
            return LIBRAW_COLORSPACE_sRGB;
        if (declared == 3)
            return LIBRAW_COLORSPACE_AdobeRGB;
        if (declared)
            return 65535;
        const auto exif = imgdata.color.ExifColorSpace;
        if (exif != LIBRAW_COLORSPACE_Unknown && exif != LIBRAW_COLORSPACE_NotFound)
            return exif;
        return imgdata.makernotes.common.ColorSpace;
    }
};

int check(int code, char *error, size_t size) {
    if (code)
        std::snprintf(error, size, "%s", LibRaw::strerror(code));
    return code;
}

// OpenMP ICVs belong to the calling task; restore them rather than changing process policy.
// Blocktime is the exception: two concurrent calls would restore each other's saved global
// setting in racing order, so the sleeping-worker policy is applied once for the process.
// Its scope is the whole process, which today reaches only LibRaw's work-sharing regions
// (the DNG SDK and OCIO reference builds compile without OpenMP).
class ThreadBudget {
    int threads = omp_get_max_threads();
    int dynamic = omp_get_dynamic();

public:
    explicit ThreadBudget(int count) {
        static std::once_flag blocktime;
        // Sleeping workers must not compete with UI work after a tile/job.
        std::call_once(blocktime, [] { kmp_set_blocktime(0); });
        omp_set_dynamic(0);
        omp_set_num_threads(count);
    }

    ~ThreadBudget() {
        omp_set_num_threads(threads);
        omp_set_dynamic(dynamic);
    }
};

int check_threads(int threads, char *error, size_t size) {
    if (threads >= 1 && threads <= 8)
        return 0;
    std::snprintf(error, size, "RAW thread budget must be between 1 and 8");
    return -1;
}

struct HeaderCapture {
    PreviewRaw &raw;
    AntitoneRawTagVisitor visitor;
    void *context;
    std::array<char, 20> capture_time{};
    bool conflicting_time = false;
};

void header_tag(void *context, int tag, int type, int count, unsigned order, void *input,
                INT64 base) {
    auto &capture = *static_cast<HeaderCapture *>(context);
    capture.raw.capture_orientation(tag);
    auto &stream = *static_cast<LibRaw_abstract_datastream *>(input);
    if (capture.visitor) {
        const AntitoneRawTag entry{tag, type, count, order, base, stream.tell(), stream.size()};
        capture.visitor(capture.context, &entry, input);
    }

    // DateTimeOriginal in the Exif IFD, not DateTime or DateTimeDigitized.
    if (tag == 0x9003 && type == 2 && count == 20 && !capture.conflicting_time) {
        std::array<char, 20> value{};
        if (stream.read(value.data(), 1, value.size()) == value.size() && value.back() == 0) {
            capture.conflicting_time =
                capture.capture_time.front() != 0 && capture.capture_time != value;
            capture.capture_time = value;
        }
    }
}

void metadata(LibRaw &raw, AntitoneRawMetadata &out) {
    const auto &d = raw.imgdata;
    const auto &s = d.sizes;
    const auto &c = d.color;
    const auto &inset = s.raw_inset_crops[0];
    libraw_decoder_info_t decoder{};
    raw.get_decoder_info(&decoder);
    std::snprintf(out.make, sizeof out.make, "%s", d.idata.make);
    std::snprintf(out.model, sizeof out.model, "%s", d.idata.model);
    std::snprintf(out.decoder, sizeof out.decoder, "%s", decoder.decoder_name);
    out.lens_disabled = 0;
    out.as_shot_wb_applied = c.as_shot_wb_applied;
    out.width = s.width;
    out.height = s.height;
    out.raw_width = s.raw_width;
    out.raw_height = s.raw_height;
    out.left_margin = s.left_margin;
    out.top_margin = s.top_margin;
    out.inset_left = inset.cleft;
    out.inset_top = inset.ctop;
    out.inset_width = inset.cwidth;
    out.inset_height = inset.cheight;
    out.flip = s.flip;
    out.colors = d.idata.colors;
    out.filters = d.idata.filters;
    out.raw_bps = c.raw_bps;
    out.black = c.black;
    out.maximum = c.maximum;
    for (int i = 0; i < 4; ++i) {
        out.cblack[i] = c.cblack[i];
        out.linear_max[i] = c.linear_max[i];
        out.cam_mul[i] = c.cam_mul[i];
        out.daylight_mul[i] = c.pre_mul[i];
    }
    // The bridge uses column-major storage, matching glam. rgb_cam is forward camera -> sRGB.
    for (int row = 0; row < 3; ++row)
        for (int col = 0; col < 3; ++col)
            out.rgb_cam[col * 3 + row] = c.rgb_cam[row][col];
}
}

extern "C" uint64_t antitone_raw_freeze(void *handle) {
    auto &raw = *static_cast<LibRaw *>(handle);
    // Frozen pixels no longer need input. Keeping the stream would lock the file on Windows.
    raw.recycle_datastream();
#if defined(__APPLE__) || defined(__linux__) || defined(_WIN32)
    const auto &d = raw.imgdata;
    const auto &internal = *raw.get_internal_data_pointer();
    // Match the explicit allocations released by pinned LibRaw::recycle, plus the owner.
    // SDK-private pools, stdlib storage and allocator-held VM are not measured.
    std::array<const void *, 11 + LIBRAW_AFDATA_MAXCOUNT> blocks = {
        handle,
        d.image,
        d.rawdata.raw_alloc,
        d.thumbnail.thumb,
        internal.internal_data.meta_data,
        internal.output_data.histogram,
        internal.output_data.oprof,
        d.color.profile,
        d.rawdata.ph1_cblack,
        d.rawdata.ph1_rblack,
        d.idata.xmpdata};
    for (size_t i = 0; i < LIBRAW_AFDATA_MAXCOUNT; ++i)
        blocks[11 + i] = d.makernotes.common.afdata[i].AFInfoData;
    const auto &owner = static_cast<PreviewRaw &>(raw);
    uint64_t total = owner.unpack_retained_bytes();
    if (owner.highlight_rgb)
        total += uint64_t(d.sizes.width) * d.sizes.height * 3 * sizeof(float);
    for (size_t i = 0; i < blocks.size(); ++i) {
        const auto *block = blocks[i];
        if (!block || std::find(blocks.begin(), blocks.begin() + i, block) != blocks.begin() + i)
            continue;
#if defined(__APPLE__)
        const auto bytes = malloc_size(block);
#elif defined(__linux__)
        const auto bytes = malloc_usable_size(const_cast<void *>(block));
#else
        const auto bytes = _msize(const_cast<void *>(block));
#endif
        if (!bytes || bytes == SIZE_MAX || bytes > UINT64_MAX - total)
            return 0;
        total += bytes;
    }
    return total;
#else
    return 0;
#endif
}

extern "C" void antitone_raw_free_image(void *handle) {
    auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(handle));
    raw.free_image();
    raw.highlight_rgb.reset();
}

extern "C" const char *antitone_raw_version() {
    return LibRaw::version();
}

#if defined(_WIN32)
// LibRaw's narrow path goes through the ANSI code page on Windows, which cannot represent most
// non-ASCII names; the wide overload keeps UTF-8 paths intact.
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

extern "C" int antitone_raw_read_tag(void *input, uint8_t *bytes, size_t count) try {
    auto &stream = *static_cast<LibRaw_abstract_datastream *>(input);
    const auto position = stream.tell();
    const auto size = stream.size();
    if (position < 0 || position > size || count > INT32_MAX || count > uint64_t(size - position))
        return 0;
    int read = 0;
    try {
        read = stream.read(bytes, 1, count);
    } catch (...) {
        stream.seek(position, SEEK_SET);
        return 0;
    }
    const auto restored = stream.seek(position, SEEK_SET);
    return restored == 0 && read >= 0 && size_t(read) == count;
} catch (...) {

    return 0;
}

extern "C" int64_t antitone_raw_data_offset(void *handle) {
    return static_cast<LibRaw *>(handle)->get_internal_data_pointer()->unpacker_data.data_offset;
}

static std::unique_ptr<PreviewRaw> open_header(const char *path, AntitoneRawTagVisitor visitor,
                                               void *context, std::array<char, 20> &capture_time,
                                               char *error, size_t size,
                                               antitone::NativeLog &diagnostic) {
    auto raw = std::make_unique<PreviewRaw>();
    raw->imgdata.params.use_camera_matrix = 1;
    HeaderCapture capture{*raw, visitor, context};
    raw->set_exifparser_handler(header_tag, &capture);
#if defined(_WIN32)
    int code = raw->open_file(wide_path(path).c_str());
#else
    int code = raw->open_file(path);
#endif
    if (code != 0)
        diagnostic.complete(code, 2);
    raw->set_exifparser_handler(nullptr, nullptr);
    if (check(code, error, size))
        return nullptr;
    capture_time = capture.conflicting_time ? std::array<char, 20>{} : capture.capture_time;
    return raw;
}

extern "C" int antitone_raw_read_capture_time(const char *path, uint8_t *out, char *error,
                                              size_t size) try {
    antitone::NativeLog diagnostic("raw", "read_capture_time");
    std::array<char, 20> capture_time{};
    if (!open_header(path, nullptr, nullptr, capture_time, error, size, diagnostic))
        return -1;
    std::memcpy(out, capture_time.data(), capture_time.size());
    diagnostic.complete();
    return 0;
} catch (const std::exception &exception) {

    std::snprintf(error, size, "%s", exception.what());
    return -1;
}

extern "C" void *antitone_raw_open(const char *path, AntitoneRawMetadata *out,
                                   AntitoneRawTagVisitor visitor, void *context, char *error,
                                   size_t size) try {
    antitone::NativeLog diagnostic("raw", "open");
    std::array<char, 20> capture_time{};
    auto raw = open_header(path, visitor, context, capture_time, error, size, diagnostic);
    if (!raw)
        return nullptr;
    if (raw->imgdata.idata.colors != 3) {
        std::snprintf(error, size, "RAW development requires three camera color channels");
        return nullptr;
    }
    if (raw->imgdata.color.as_shot_wb_applied) {
        for (int c = 0; c < 3; ++c) {
            const auto gain = raw->imgdata.color.cam_mul[c];
            if (!std::isfinite(gain) || gain <= 0.00001f) {
                std::snprintf(error, size, "Pre-balanced RAW has no usable as-shot white balance");
                return nullptr;
            }
        }
    }
    metadata(*raw, *out);
    std::memcpy(out->capture_time, capture_time.data(), capture_time.size());
    diagnostic.complete();
    return static_cast<LibRaw *>(raw.release());
} catch (const std::bad_alloc &) {

    // Allocation failure must not unwind across the Rust C ABI.
    std::snprintf(error, size, "Unable to allocate LibRaw developer");
    return nullptr;
}

extern "C" int antitone_raw_thumbnail(void *handle, uint32_t preview_edge,
                                      AntitoneRawThumbnail *out, char *error, size_t size) try {
    *out = {};
    auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(handle));
    const auto &list = raw.imgdata.thumbs_list;
    int selected = -1;
    uint64_t selected_area = 0;
    bool sufficient = false;
    constexpr unsigned max_edge = 8192;
    constexpr unsigned max_bytes = 8 * 1024 * 1024;
    constexpr uint64_t max_pixels = 96 * 1024 * 1024 / 3;
    for (int index = 0; index < list.thumbcount; ++index) {
        const auto &item = list.thumblist[index];
        const bool jpeg = item.tformat == LIBRAW_INTERNAL_THUMBNAIL_JPEG;
        const bool rgb = item.tformat == LIBRAW_INTERNAL_THUMBNAIL_PPM &&
                         ((item.tmisc >> 5) & 7) == 3 && (item.tmisc & 31) == 8;
        if ((!jpeg && !rgb) || !item.twidth || !item.theight || item.twidth > max_edge ||
            item.theight > max_edge || uint64_t(item.twidth) * item.theight > max_pixels ||
            !item.tlength || item.tlength > max_bytes ||
            (rgb && raw.preview_color_space(item.toffset) != LIBRAW_COLORSPACE_sRGB &&
             raw.preview_color_space(item.toffset) != LIBRAW_COLORSPACE_AdobeRGB))
            continue;
        const bool enough = item.twidth >= preview_edge || item.theight >= preview_edge;
        const uint64_t area = uint64_t(item.twidth) * item.theight;
        const bool better_size = enough ? area < selected_area : area > selected_area;
        if (selected < 0 || (enough && !sufficient) || (enough == sufficient && better_size)) {
            selected = index;
            selected_area = area;
            sufficient = enough;
        }
    }
    if (selected < 0)
        return 0;
    int code = raw.unpack_thumb_ex(selected);
    if (check(code, error, size))
        return code;
    const auto &thumb = raw.imgdata.thumbnail;
    const bool jpeg = thumb.tformat == LIBRAW_THUMBNAIL_JPEG;
    const bool rgb = thumb.tformat == LIBRAW_THUMBNAIL_BITMAP && thumb.tcolors == 3 &&
                     uint64_t(thumb.twidth) * thumb.theight * 3 == thumb.tlength;
    if ((!jpeg && !rgb) || !thumb.thumb || !thumb.tlength || thumb.tlength > max_bytes ||
        !thumb.twidth || !thumb.theight || thumb.twidth > max_edge || thumb.theight > max_edge ||
        uint64_t(thumb.twidth) * thumb.theight > max_pixels)
        return 0;
    // Borrowed until the handle's next thumbnail extraction or close; Rust copies before either.
    out->data = reinterpret_cast<const uint8_t *>(thumb.thumb);
    out->bytes = thumb.tlength;
    out->width = thumb.twidth;
    out->height = thumb.theight;
    out->flip = raw.preview_flip(list.thumblist[selected].toffset, list.thumblist[selected].tflip);
    out->color_space = raw.preview_color_space(list.thumblist[selected].toffset);
    out->format = jpeg ? 1 : 2;
    return 0;
} catch (const std::bad_alloc &) {

    std::snprintf(error, size, "Unable to allocate embedded preview");
    return -1;
}

extern "C" int antitone_raw_is_dng(const void *handle) {
    return static_cast<const LibRaw *>(handle)->imgdata.idata.dng_version != 0;
}

extern "C" int antitone_raw_unpack(void *handle, int threads, char *error, size_t size) {
    antitone::NativeLog diagnostic("raw", "unpack");
    if (check_threads(threads, error, size))
        return -1;
    ThreadBudget budget(threads);
    auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(handle));
    raw.prepare_unpack();
    int code = raw.unpack();
    if (code != 0)
        diagnostic.complete(code, 2);
    if (check(code, error, size))
        return code;
    diagnostic.complete();
    return 0;
}

extern "C" const char *antitone_raw_unpack_backend(const void *handle) {
    const auto &raw = *static_cast<const LibRaw *>(handle);
    return raw.imgdata.process_warnings & LIBRAW_WARN_RAWSPEED3_PROCESSED ? "rawspeed" : "libraw";
}

extern "C" int antitone_raw_unpack_status(const void *handle) {
    return static_cast<const PreviewRaw *>(static_cast<const LibRaw *>(handle))->rawspeed_status();
}

extern "C" int antitone_raw_develop(void *handle, const double *wb, int output_color, int threads,
                                    const AntitoneRawDemosaicer *demosaicer, int libraw_reference,
                                    AntitoneRawView *view, char *error, size_t size) try {
    antitone::NativeLog diagnostic("raw", "develop");
    if (check_threads(threads, error, size))
        return -1;
    ThreadBudget budget(threads);
    auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(handle));
    raw.highlight_rgb.reset();
    auto &p = raw.imgdata.params;
    for (int c = 0; c < 4; ++c)
        p.user_mul[c] = static_cast<float>(wb[c]);
    // LibRaw undoes baked-in WB on RGB only. Its unused fourth gain still participates
    // in maximum-gain normalization, so give it the effective green, not unadjusted WB.
    if (raw.imgdata.color.as_shot_wb_applied)
        p.user_mul[3] = p.user_mul[1] / raw.imgdata.color.cam_mul[1];
    p.output_color = output_color;
    p.output_bps = 16;
    p.gamm[0] = p.gamm[1] = 1.0;
    p.no_auto_bright = 1;
    p.adjust_maximum_thr = 0.0f;
    p.use_auto_wb = p.use_camera_wb = 0;
    p.no_auto_scale = 0;
    p.highlight = 1;
    // Ratio-based Bayer reconstruction avoids borrowing absolute green texture into
    // weak channels. X-Trans retains its three-pass interpolation; RGB bypasses it.
    p.user_qual = raw.imgdata.idata.filters == 9 ? 3 : 11;
    p.half_size = 0;
    p.four_color_rgb = 0;
    p.med_passes = p.fbdd_noiserd = p.green_matching = 0;
    p.threshold = 0.0f;
    p.exp_correc = 0;
    p.user_flip = 0;
    p.use_fuji_rotate = 0;
    p.camera_profile = p.output_profile = nullptr;

    const auto black = output_color == 0 ? raw.development_black() : std::array<float, 3>{};
    int code = raw.process_with_demosaic(demosaicer, libraw_reference != 0);
    if (code != 0)
        diagnostic.complete(code, 2);
    if (check(code, error, size))
        return code;
    const auto &d = raw.imgdata;
    if (!d.image || d.idata.colors != 3) {
        std::snprintf(error, size, "Developer did not return a three-channel camera image");
        return -1;
    }
    if (output_color == 0)
        raw.repair_highlights(threads, black);
    view->pixels = reinterpret_cast<const uint16_t *>(d.image);
    view->rgb = raw.highlight_rgb.get();
    view->width = d.sizes.width;
    view->height = d.sizes.height;
    view->maximum = d.color.maximum;
    view->data_maximum = d.color.data_maximum;
    view->warnings = d.process_warnings;
    view->custom_demosaic = raw.used_custom_demosaic();
    for (int c = 0; c < 4; ++c)
        view->pre_mul[c] = d.color.pre_mul[c];
    diagnostic.complete();
    return 0;
}

catch (const BayerFailure &failure) {

    std::snprintf(error, size, "%s", failure.reason);
    return -1;
}

catch (const std::bad_alloc &) {
    std::snprintf(error, size, "Unable to allocate highlight development");
    return -1;
}

extern "C" void antitone_raw_close(void *handle) {
    delete static_cast<LibRaw *>(handle);
}
