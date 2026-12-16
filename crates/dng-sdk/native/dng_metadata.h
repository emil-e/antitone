#pragma once

#include "dng_bridge.h"
#include "dng_exif.h"
#include "dng_ifd.h"
#include "dng_info.h"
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

// The SDK parses the TIFF directory graph and image tags. Keep the two container
// facts that its processed metadata cannot supply verbatim: the original EXIF
// field (including conflicts) and a rendered IFD's own ICC profile location.
class Info final : public dng_info {
    struct Profile {
        uint64 offset = 0;
        uint32 bytes = 0;
        bool invalid = false;
    };

    std::map<const dng_ifd *, Profile> profiles;
    std::array<uint8, 20> original{};
    bool conflicting = false;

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
