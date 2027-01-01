#pragma once

#include "dng_bridge.h"
#include "dng_exceptions.h"
#include "dng_exif.h"
#include "dng_ifd.h"
#include "dng_info.h"
#include "dng_shared.h"
#include "dng_stream.h"
#include "dng_tag_codes.h"
#include "dng_tag_types.h"
#include "dng_tag_values.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <map>
#include <stdexcept>
#include <vector>

namespace antitone_dng {

// Preserve declarations that SDK processing can round, replace or detach from
// their IFD. The SDK remains responsible for walking and bounding the TIFF graph.
class Info final : public dng_info {
    struct Profile {
        uint64 offset = 0;
        uint32 bytes = 0;
        bool invalid = false;
    };

    std::map<const dng_ifd *, Profile> profiles;
    std::array<uint8, 20> original{};
    bool conflicting = false;

    AntitoneDngLinearTags linear{};
    bool ambiguous = false;
    bool has_white = false;
    bool preview_space_declared = false;

    void linear_tag(dng_stream &stream, uint32 tag, uint32 type, uint32 count, uint64 offset) {
        PreserveStreamReadPosition save(stream);
        const auto text = [&](auto &field) {
            if (*field || type != ttAscii || count < 2 || count > sizeof field) {
                ambiguous = true;
                return;
            }
            stream.SetReadPosition(offset);
            stream.Get(field, count);
            ambiguous |= field[count - 1] || std::memchr(field, 0, count - 1);
        };
        switch (tag) {
        case tcColorMatrix1:
            if (linear.matrix[0][1] || type != ttSRational || count != 9) {
                ambiguous = true;
                break;
            }
            stream.SetReadPosition(offset);
            for (auto &pair : linear.matrix) {
                pair[0] = stream.Get_int32();
                pair[1] = stream.Get_int32();
                ambiguous |= pair[1] <= 0;
            }
            break;
        case tcAsShotWhiteXY:
            ambiguous |= has_white || type != ttRational || count != 2;
            has_white = true;
            break;
        case tcSoftware:
            text(linear.software);
            break;
        case tcUniqueCameraModel:
            text(linear.unique_model);
            break;
        case 285: // TIFF PageName
            text(linear.page_name);
            break;
        case tcCalibrationIlluminant1:
        case tcColorMatrix2:
        case tcColorMatrix3:
        case tcForwardMatrix1:
        case tcCameraCalibration1:
        case tcAnalogBalance:
        case tcAsShotNeutral:
        case tcAsShotICCProfile:
        case tcCurrentICCProfile:
        case tcExtraCameraProfiles:
        case tcColorimetricReference:
            ambiguous = true;
            break;
        }
    }

    static bool rgb(const dng_ifd &image, uint32 depth) {
        if (image.fSamplesPerPixel != 3 || image.fCompression != ccUncompressed ||
            image.fPlanarConfiguration != pcInterleaved)
            return false;
        for (uint32 i = 0; i < 3; ++i)
            if (image.fSampleFormat[i] != sfUnsignedInteger || image.fBitsPerSample[i] != depth)
                return false;
        return true;
    }

    void ParseTag(dng_host &host, dng_stream &stream, dng_exif *exif, dng_shared *shared,
                  dng_ifd *ifd, uint32 parent, uint32 tag, uint32 type, uint32 count, uint64 offset,
                  int64 delta) override {
        if ((parent == 0 || parent == tcExifIFD) && tag == tcDateTimeOriginal && type == ttAscii &&
            count == original.size()) {
            std::array<uint8, 20> value{};
            stream.SetReadPosition(offset);
            stream.Get(value.data(), count);
            if (!value.back()) {
                conflicting |= original.front() && original != value;
                original = value;
            }
        }
        if (parent == 0 && !ambiguous) {
            try {
                linear_tag(stream, tag, type, count, offset);
            } catch (const dng_exception &) {
                ambiguous = true;
            }
        }
        // PostParse fills in sRGB for previews that never declared a colour space.
        if (ifd && tag == tcPreviewColorSpace)
            preview_space_declared = true;
        if (ifd && tag == tcICCProfile) {
            auto &profile = profiles[ifd];
            if (profile.bytes || type != ttUndefined || !count || count > 8 * 1024 * 1024)
                profile.invalid = true;
            profile.offset = offset;
            profile.bytes = count;
        }
        dng_info::ParseTag(host, stream, exif, shared, ifd, parent, tag, type, count, offset,
                           delta);
    }

    uint32 color_space(const dng_ifd &ifd) const {
        switch (ifd.fPreviewInfo.fColorSpace) {
        case previewColorSpace_sRGB:
            return 1;
        case previewColorSpace_AdobeRGB:
            return 2;
        case previewColorSpace_MaxEnum:
            // DNG PreviewColorSpace defaults to sRGB for colour previews.
            // An explicit Unknown is distinct from an absent tag.
            if (fExif->fColorSpace == 1 || fExif->fColorSpace == 2)
                return fExif->fColorSpace;
            return ifd.fSamplesPerPixel == 3 && (ifd.fPhotometricInterpretation == piRGB ||
                                                 ifd.fPhotometricInterpretation == piYCbCr)
                       ? 1
                       : 0;
        default:
            return 0;
        }
    }

    struct Candidate {
        const dng_ifd *ifd = nullptr;
        uint64 jpeg_offset = 0;
        uint32 bytes = 0;
        uint32 bits = 0;

        bool prefers(const dng_ifd &other, uint32 preferred_edge) const {
            if (!ifd)
                return true;
            const auto sufficient = [preferred_edge](const dng_ifd &image) {
                return std::max(image.fImageWidth, image.fImageLength) >= preferred_edge;
            };
            if (sufficient(other) != sufficient(*ifd))
                return sufficient(other);
            const auto current = ifd->fImageWidth * ifd->fImageLength;
            const auto next = other.fImageWidth * other.fImageLength;
            return sufficient(other) ? next < current : next > current;
        }
    };

    void consider(Candidate &best, const dng_ifd &ifd, uint32 preferred_edge) const {
        const auto w = ifd.fImageWidth, h = ifd.fImageLength;
        // Alternative renderings are opt-in, not different sizes of the primary rendering.
        if (ifd.fNewSubFileType != sfPreviewImage || !w || !h || w > 8192 || h > 8192 ||
            uint64(w) * h * 3 > 96 * 1024 * 1024 || !best.prefers(ifd, preferred_edge))
            return;
        const auto profile = profiles.find(&ifd);
        if (profile != profiles.end() && profile->second.invalid)
            return;
        if (ifd.fCompression == ccOldJPEG || ifd.fCompression == ccJPEG) {
            // Keep the entire JPEG so its embedded ICC and EXIF remain authoritative.
            uint64 offset = ifd.fJPEGInterchangeFormat;
            uint64 bytes = ifd.fJPEGInterchangeFormatLength;
            if (!offset && ifd.fTileOffsetsCount == 1 && ifd.fTileByteCountsCount == 1) {
                offset = ifd.fTileOffset[0];
                bytes = ifd.fTileByteCount[0];
            }
            if (offset && bytes && bytes <= 8 * 1024 * 1024 && !ifd.fJPEGTablesCount &&
                ifd.fBitsPerSample[0] == 8)
                best = {&ifd, offset, uint32(bytes), 0};
            return;
        }

        const auto bits = ifd.fBitsPerSample[0];
        if (ifd.fCompression != ccUncompressed || ifd.fPhotometricInterpretation != piRGB ||
            ifd.fSamplesPerPixel != 3 || ifd.fPlanarConfiguration != pcInterleaved ||
            (bits != 8 && bits != 16) || ifd.fPredictor != cpNullPredictor || ifd.fFillOrder != 1 ||
            ifd.fRowInterleaveFactor != 1 || ifd.fColumnInterleaveFactor != 1 ||
            ifd.fSubTileBlockRows != 1 || ifd.fSubTileBlockCols != 1 || !ifd.fUsesStrips ||
            ifd.fUsesTiles || w * h * 3 > 8 * 1024 * 1024 ||
            (profile == profiles.end() && !color_space(ifd)))
            return;
        for (uint32 p = 0; p < 3; ++p) {
            if ((ifd.fBitsPerSample[p] && ifd.fBitsPerSample[p] != bits) ||
                ifd.fSampleFormat[p] != sfUnsignedInteger)
                return;
        }
        const uint32 strips = ifd.fTileLength ? 1 + (h - 1) / ifd.fTileLength : 1;
        if (ifd.fTileOffsetsCount == strips && ifd.fTileByteCountsCount == strips)
            best = {&ifd, 0, w * h * 3 * (bits / 8), bits};
    }

    static void read_rgb(dng_stream &stream, const dng_ifd &ifd, std::vector<uint8> &data) {
        // dng_ifd caches small strip tables inline. Larger ones stay in the
        // stream. Read each table sequentially, then assemble even disjoint strips.
        const uint32 count = ifd.fTileOffsetsCount;
        std::vector<uint64> offsets(count);
        if (count > dng_ifd::kMaxTileInfo)
            stream.SetReadPosition(ifd.fTileOffsetsOffset);
        for (uint32 i = 0; i < count; ++i)
            offsets[i] = count > dng_ifd::kMaxTileInfo
                             ? stream.TagValue_uint64(ifd.fTileOffsetsType)
                             : ifd.fTileOffset[i];
        if (count > dng_ifd::kMaxTileInfo)
            stream.SetReadPosition(ifd.fTileByteCountsOffset);
        const uint32 rows =
            ifd.fTileLength ? std::min(ifd.fTileLength, ifd.fImageLength) : ifd.fImageLength;
        const uint32 stride = rows * (data.size() / ifd.fImageLength);
        for (uint32 i = 0; i < count; ++i) {
            const uint64 declared = count > dng_ifd::kMaxTileInfo
                                        ? stream.TagValue_uint64(ifd.fTileByteCountsType)
                                        : ifd.fTileByteCount[i];
            if (declared != std::min<uint32>(stride, data.size() - i * stride))
                throw std::runtime_error("Invalid DNG RGB preview strip size");
        }
        for (uint32 i = 0; i < count; ++i) {
            const auto bytes = std::min<uint32>(stride, data.size() - i * stride);
            if (offsets[i] < 8 || offsets[i] > stream.Length() ||
                bytes > stream.Length() - offsets[i])
                throw std::runtime_error("Invalid DNG RGB preview strip offset");
            stream.SetReadPosition(offsets[i]);
            stream.Get(data.data() + i * stride, bytes);
        }
    }

public:
    // The reduced IFD's ICC is *not* a raw profile. Expose one candidate only
    // for a simple LinearRaw SubIFD, with no competing declarations. Read no pixels.
    AntitoneDngLinearTags linear_tags(dng_stream &stream, std::vector<uint8> &icc) const {
        if (ambiguous || !has_white || !linear.matrix[0][1] || !*linear.software ||
            !*linear.unique_model || fIFD.size() != 2 || fMainIndex != 1 ||
            fIFD[1]->fPhotometricInterpretation != piLinearRaw || !rgb(*fIFD[1], 16) ||
            fIFD[1]->fLinearizationTableCount)
            return {};
        auto result = linear;
        result.version = fShared->fDNGVersion;
        result.preview_depth = fIFD[0]->fBitsPerSample[0];
        const auto preview = [&](const dng_ifd *image) {
            return image->fNewSubFileType == sfPreviewImage &&
                   image->fPhotometricInterpretation == piRGB &&
                   rgb(*image, result.preview_depth) && image->fImageWidth &&
                   image->fImageWidth < fIFD[1]->fImageWidth && image->fImageLength &&
                   image->fImageLength < fIFD[1]->fImageLength;
        };
        if (!preview(fIFD[0]))
            return {};
        if (result.preview_depth == 8 && profiles.empty() && fChainedIFD.empty() &&
            !preview_space_declared)
            return result;
        if (result.preview_depth != 16)
            return {};

        // An ambiguous preview invalidates the association, not ColorMatrix1.
        if (preview_space_declared || !profiles.count(fIFD[0]) || profiles.size() > 2 ||
            fChainedIFD.size() > 2)
            return result;
        for (auto *image : fChainedIFD) {
            if (image->fNewSubFileType != sfTransparencyMask &&
                (!preview(image) || !profiles.count(image)))
                return result;
        }
        for (const auto &chain : fChainedSubIFD)
            if (!chain.empty())
                return result;

        PreserveStreamReadPosition save(stream);
        try {
            std::vector<uint8> copy;
            for (const auto &[image, profile] : profiles) {
                if (!preview(image) || profile.invalid || profile.bytes > 1024 * 1024)
                    return result;
                copy.resize(profile.bytes);
                stream.SetReadPosition(profile.offset);
                stream.Get(copy.data(), profile.bytes);
                if (icc.empty())
                    icc.swap(copy);
                else if (icc != copy)
                    return result;
            }
        } catch (const dng_exception &) {
            return result;
        }
        result.preview_icc = Slice<uint8>::of(icc);
        return result;
    }

    void capture_time(AntitoneDngCapture &capture) const {
        if (!conflicting)
            std::memcpy(capture.capture_time, original.data(), original.size());
    }

    // Resolve the IFD and EXIF declarations before PostParse fills missing tags.
    void preview(dng_stream &stream, uint32 preferred_edge, AntitoneDngPreview &view,
                 std::vector<uint8> &data, std::vector<uint8> &icc) const {
        Candidate best;
        for (auto *ifd : fIFD)
            consider(best, *ifd, preferred_edge);
        for (auto *ifd : fChainedIFD)
            consider(best, *ifd, preferred_edge);
        for (const auto &chain : fChainedSubIFD)
            for (auto *ifd : chain)
                consider(best, *ifd, preferred_edge);
        if (!best.ifd)
            return;
        const auto &ifd = *best.ifd;
        data.resize(best.bytes);
        if (best.jpeg_offset) {
            stream.SetReadPosition(best.jpeg_offset);
            stream.Get(data.data(), best.bytes);
        } else {
            read_rgb(stream, ifd, data);
        }
        const auto profile = profiles.find(&ifd);
        if (profile != profiles.end()) {
            icc.resize(profile->second.bytes);
            stream.SetReadPosition(profile->second.offset);
            stream.Get(icc.data(), profile->second.bytes);
        }
        view = {data.data(),     icc.data(),       best.bytes,       uint32(icc.size()),
                ifd.fImageWidth, ifd.fImageLength, ifd.fOrientation, color_space(ifd),
                best.bits,       fBigEndian};
    }
};

} // namespace antitone_dng
