#include "raw_bridge.h"
#include "logging.h"
#include "rawspeed/adapter.h"
#include <libraw/libraw.h>
#include <algorithm>
#include <array>
#include <cstdio>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#if defined(_WIN32)
#include <windows.h>
#endif

static_assert(sizeof(AntitoneRawMetadata) == 448);
static_assert(sizeof(AntitoneRawTag) == 40);
static_assert(LIBRAW_IFD_MAXCOUNT == 10); // Matches Rust's bounded callback directory table.
static_assert(sizeof(AntitoneRawCapture) == 104);
static_assert(sizeof(AntitoneRawThumbnail) == 32);

namespace {
class PreviewRaw : public LibRaw {
    std::array<bool, LIBRAW_IFD_MAXCOUNT> oriented_ifds{};

    void capture_levels(AntitoneRawCapture &out);

public:
    int get_decoder_info(libraw_decoder_info_t *info) override {
        const int code = LibRaw::get_decoder_info(info);
        if (code)
            return code;
        // Phase One correction reads tightly packed rows. Only the LibRaw decoder
        // also supplies its row/column black tables and corrected white level.
        if (is_phaseone_compressed()) {
            info->decoder_flags &= ~LIBRAW_DECODER_TRYRAWSPEED3;
            return 0;
        }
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

    int rawspeed_status() const {
        return antitone_rawspeed_status(_rawspeed3_handle);
    }

    int capture(uint16_t *samples, size_t count, AntitoneRawCapture &out);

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

void capture_cfa(LibRaw &raw, AntitoneRawCapture &out) {
    const auto filters = raw.imgdata.idata.filters;
    if (!filters)
        return;

    // fcol addresses the active image. COLOR instead remaps packed Fuji SuperCCD
    // coordinates; raw2image has already placed these on their rectangular grid.
    if (filters == LIBRAW_XTRANS) {
        out.period = 6;
        unsigned colors = 0;
        for (int i = 0; i < 36; ++i) {
            const int c = raw.fcol(i / 6, i % 6);
            if (c < 0 || c > 2)
                throw std::runtime_error("Non-RGB site in 6×6 RAW mosaic");
            out.cfa[i] = uint8_t(c);
            colors |= 1u << c;
        }
        if (colors != 7)
            throw std::runtime_error("Incomplete RGB channels in 6×6 RAW mosaic");
        return;
    }

    // LibRaw's packed filter word describes eight rows of two sites each.
    if (filters <= 1000 || filters != (filters & 0xffu) * 0x01010101u)
        throw std::runtime_error("Unsupported RAW mosaic repeat");
    out.period = 2;
    for (int i = 0; i < 4; ++i)
        out.cfa[i] = uint8_t(raw.fcol(i / 2, i % 2));
    const auto *cfa = out.cfa;
    const auto red = std::find(cfa, cfa + 4, 0) - cfa;
    const auto green = std::count(cfa, cfa + 4, 1);
    const auto second_green = std::count(cfa, cfa + 4, 3);
    if (red == 4 || cfa[3 - red] != 2 || green == 0 || green + second_green != 2)
        throw std::runtime_error("Unsupported non-Bayer 2×2 RAW mosaic");
}

void copy_capture_samples(const libraw_data_t &data, const AntitoneRawCapture &capture, bool direct,
                          uint16_t *samples) {
    const auto &sensor = data.rawdata;
    const auto &s = sensor.sizes;
    const bool mix_green = sensor.ioparams.mix_green != 0;

#pragma omp parallel for schedule(static)
    for (int y = 0; y < s.height; ++y) {
        const size_t row = size_t(y) * s.width;
        if (direct) {
            const auto offset = size_t(y + s.top_margin) * (s.raw_pitch / 2) + s.left_margin;
            std::copy_n(sensor.raw_image + offset, s.width, samples + row);
        } else if (capture.period) {
            const auto *channels = capture.cfa + y % capture.period * capture.period;
            unsigned phase = 0;
            for (int x = 0; x < s.width; ++x) {
                samples[row + x] = data.image[row + x][channels[phase]];
                if (++phase == capture.period)
                    phase = 0;
            }
        } else {
            for (int x = 0; x < s.width; ++x) {
                const auto &pixel = data.image[row + x];
                auto *rgb = samples + (row + x) * 3;
                rgb[0] = pixel[0];
                rgb[1] = mix_green ? (pixel[1] + pixel[3]) / 2 : pixel[1];
                rgb[2] = pixel[2];
            }
        }
    }
}

void PreviewRaw::capture_levels(AntitoneRawCapture &out) {
    auto &color = imgdata.color;
    auto *black = color.cblack;
    if (uint64_t(black[4]) * black[5] > LIBRAW_CBLACK_SIZE - 6)
        throw std::runtime_error("Invalid RAW black pattern");

    // When both greens occupy slot 1, adjust_bl still assigns the second
    // site's repeat offset to slot 3. Supply its shared base before folding.
    const bool shared_green = out.period == 2 && std::count(out.cfa, out.cfa + 4, 1) == 2;
    if (shared_green) {
        if (!black[3])
            black[3] = black[1];
        if (!color.linear_max[3])
            color.linear_max[3] = color.linear_max[1];
        const auto second = out.cfa[2] == 1 ? 2 : 3;
        out.cfa[second] = 3;
    }
    adjust_bl();
    if (black[4] && black[5]) {
        out.rows = black[4];
        out.columns = black[5];
        out.residual = black + 6;
    }
    for (int c = 0; c < 4; ++c) {
        out.black[c] = black[c];
        out.white[c] = color.maximum;
        const auto limit = color.linear_max[c];
        if (!color.as_shot_wb_applied && limit > black[c] && limit <= UINT16_MAX)
            out.linear_max[c] = limit;
    }
    if (imgdata.rawdata.ioparams.mix_green) {
        // Multi-shot RGBG decoders supply two green observations per pixel.
        out.black[1] = (black[1] + black[3]) / 2;
        out.linear_max[1] = 0;
    }
}

int PreviewRaw::capture(uint16_t *samples, size_t count, AntitoneRawCapture &out) {
    const auto &sensor = imgdata.rawdata;
    const auto &s = sensor.sizes;
    const bool mosaic = sensor.iparams.filters != 0;
    if (sensor.iparams.colors != 3 || std::strncmp(sensor.iparams.cdesc, "RGB", 3) != 0)
        throw std::runtime_error("Expected three RGB camera channels");
    if (!s.width || !s.height || size_t(s.width) * s.height * (mosaic ? 1 : 3) != count ||
        (mosaic ? !sensor.raw_image : !sensor.color3_image && !sensor.color4_image))
        throw std::runtime_error("Unexpected unpacked RAW raster");
    if (!sensor.ioparams.fuji_width &&
        (s.left_margin + s.width > s.raw_width || s.top_margin + s.height > s.raw_height))
        throw std::runtime_error("Active RAW area exceeds the decoded raster");

    // Without decoder corrections raw2image would just scatter our plane into
    // an eight-byte-per-site temporary. Restore the same unpacked metadata and
    // copy pitched rows directly in this case.
    const bool direct = mosaic && !sensor.ioparams.fuji_width && !sensor.ioparams.zero_is_bad &&
                        !is_phaseone_compressed() && !is_canon_600();
    if (direct) {
        if (s.raw_pitch % 2 || s.raw_pitch / 2 < unsigned(s.left_margin + s.width))
            throw std::runtime_error("Invalid RAW row pitch");
        raw2image_start();
    } else if (const int code = raw2image_ex(0)) { // No inline pedestal subtraction.
        return code;
    }

    struct Release {
        LibRaw &raw;

        ~Release() {
            raw.free_image();
        }
    } release{*this};

    if (imgdata.sizes.iwidth != s.width || imgdata.sizes.iheight != s.height)
        throw std::runtime_error("Unexpected RAW capture dimensions");
    out = {};
    capture_cfa(*this, out);
    if (sensor.ioparams.zero_is_bad)
        remove_zeroes();
    copy_capture_samples(imgdata, out, direct, samples);
    capture_levels(out);
    return 0;
}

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

// Canon's DefaultCropAbsolute ends are inclusive. LibRaw's metadata fallback can
// exclude the final row and column even when the independent inset includes both.
void reconcile_canon_frame(LibRaw &raw) {
    auto &data = raw.imgdata;
    if (data.idata.maker_index != LIBRAW_CAMERAMAKER_Canon)
        return;

    auto &s = data.sizes;
    const auto &canon = data.makernotes.canon;
    const auto &bounds = canon.DefaultCropAbsolute;
    const auto &crop = s.raw_inset_crops[0];
    if (canon.SensorWidth == s.raw_width && canon.SensorHeight == s.raw_height &&
        bounds.l == s.left_margin && bounds.t == s.top_margin &&
        bounds.r == s.left_margin + s.width && bounds.b == s.top_margin + s.height &&
        crop.cleft == s.left_margin && crop.ctop == s.top_margin && crop.cwidth == s.width + 1 &&
        crop.cheight == s.height + 1 && raw.adjust_to_raw_inset_crop(1)) {
        s.iwidth = s.width;
        s.iheight = s.height;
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
    out.as_shot_wb_applied = c.as_shot_wb_applied;
    out.width = s.width;
    out.height = s.height;
    out.left_margin = s.left_margin;
    out.top_margin = s.top_margin;
    out.inset_left = inset.cleft;
    out.inset_top = inset.ctop;
    out.inset_width = inset.cwidth;
    out.inset_height = inset.cheight;
    out.flip = s.flip;
    out.filters = d.idata.filters;
    out.raw_bps = c.raw_bps;
    for (int i = 0; i < 3; ++i) {
        out.cam_mul[i] = c.cam_mul[i];
        out.daylight_mul[i] = c.pre_mul[i];
    }
    // The bridge uses column-major storage, matching glam. rgb_cam is forward camera -> sRGB.
    for (int row = 0; row < 3; ++row)
        for (int col = 0; col < 3; ++col)
            out.rgb_cam[col * 3 + row] = c.rgb_cam[row][col];
}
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
        std::snprintf(error, size, "RAW capture requires three camera color channels");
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
    reconcile_canon_frame(*raw);
    metadata(*raw, *out);
    std::memcpy(out->capture_time, capture_time.data(), capture_time.size());
    diagnostic.complete();
    return static_cast<LibRaw *>(raw.release());
} catch (const std::bad_alloc &) {

    // Allocation failure must not unwind across the Rust C ABI.
    std::snprintf(error, size, "Unable to allocate LibRaw decoder");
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

extern "C" int antitone_raw_capture(void *handle, int threads, uint16_t *samples, size_t count,
                                    AntitoneRawCapture *capture, char *error, size_t size) try {
    antitone::NativeLog diagnostic("raw", "capture");
    if (check_threads(threads, error, size))
        return -1;
    ThreadBudget budget(threads);
    auto &raw = *static_cast<PreviewRaw *>(static_cast<LibRaw *>(handle));
    const int code = raw.capture(samples, count, *capture);
    if (check(code, error, size))
        return code;
    diagnostic.complete();
    return 0;
} catch (const std::exception &exception) {

    std::snprintf(error, size, "%s", exception.what());
    return -1;
} catch (...) {
    std::snprintf(error, size, "Failed to prepare RAW measurements");
    return -1;
}

extern "C" void antitone_raw_close(void *handle) {
    delete static_cast<LibRaw *>(handle);
}
