#pragma once

#include "dng_bridge.h"
#include "dng_camera_profile.h"
#include "dng_color_spec.h"
#include "dng_negative.h"

#include <array>
#include <vector>

struct AntitoneDngMatrix {
    double columns[9];
};

struct AntitoneDngMap {
    antitone_dng::Slice<dng_hue_sat_map::HSBModify> deltas;
    uint32_t dimensions[3], encoding;
};

struct AntitoneDngIlluminant {
    uint32_t light;
    double white_xy[2], temperature;
    AntitoneDngMatrix color, forward, calibration;
    bool has_forward, has_calibration;
    AntitoneDngMap hue_sat;
};

struct AntitoneDngProfile {
    AntitoneDngIlluminant illuminants[3];
    uint32_t illuminant_count;
    bool calibration_matches;
    double analog_balance[3];
    AntitoneDngMap look_table;
    antitone_dng::Slice<std::array<double, 2>> tone_curve;
    uint32_t tone_method;
    AntitoneDngMatrix unity, daylight, as_shot;
    bool has_neutral, has_white_xy;
    double neutral[3], white_xy[2];
};

namespace antitone_dng {

// The view borrows only these plain arrays. No SDK object crosses the transaction boundary.
class ProfileStorage {
    using Delta = dng_hue_sat_map::HSBModify;
    static_assert(sizeof(Delta) == 3 * sizeof(float));
    std::vector<Delta> hue_sat[3], look;
    std::vector<std::array<double, 2>> curve;

    static AntitoneDngMap table(const dng_hue_sat_map &map, uint32 encoding,
                                std::vector<Delta> &storage) {
        AntitoneDngMap view{};
        if (map.IsValid()) {
            map.GetDivisions(view.dimensions[0], view.dimensions[1], view.dimensions[2]);
            // DeltasCount checks the product of the three dimensions for overflow.
            const auto *data = map.GetConstDeltas();
            storage.assign(data, data + map.DeltasCount());
            view.deltas = Slice<Delta>::of(storage);
            view.encoding = encoding;
        }
        return view;
    }

    static AntitoneDngMatrix matrix(const dng_matrix &value) {
        require(value.Rows() == 3 && value.Cols() == 3,
                "Expected a three-channel DNG profile matrix");
        AntitoneDngMatrix result{};
        for (uint32 row = 0; row < 3; ++row) {
            for (uint32 col = 0; col < 3; ++col) {
                result.columns[3 * col + row] = value[row][col];
            }
        }
        return result;
    }

public:
    AntitoneDngProfile profile(const dng_negative &negative, const dng_vector &neutral,
                               const dng_xy_coord &white_xy) {
        // Same default selection as MakeColorSpec, shared by the numerical profile and transforms.
        dng_camera_profile selected;
        require(negative.GetProfileByID(dng_camera_profile_id(), selected),
                "Missing DNG camera profile");
        dng_color_spec spec(negative, &selected);
        AntitoneDngProfile result{};
        result.calibration_matches =
            negative.CameraCalibrationSignature() == selected.ProfileCalibrationSignature();
        for (uint32 i = 0; i < 3; ++i) {
            result.analog_balance[i] = negative.AnalogBalance(i);
        }
        const auto add = [&](uint32 light, const dng_illuminant_data &data, double temperature,
                             const dng_matrix &color, const dng_matrix &forward,
                             const dng_matrix &calibration, const dng_hue_sat_map &map) {
            const auto index = result.illuminant_count++;
            auto &entry = result.illuminants[index];
            entry.light = light;
            const auto xy = dng_illuminant_data(light, &data).WhiteXY();
            entry.white_xy[0] = xy.x;
            entry.white_xy[1] = xy.y;
            entry.temperature = temperature;
            entry.color = matrix(color);
            if (forward.NotEmpty()) {
                entry.forward = matrix(forward);
                entry.has_forward = true;
            }
            if (calibration.NotEmpty()) {
                entry.calibration = matrix(calibration);
                entry.has_calibration = true;
            }
            entry.hue_sat = table(map, selected.HueSatMapEncoding(), hue_sat[index]);
        };
        add(selected.CalibrationIlluminant1(), selected.IlluminantData1(),
            selected.CalibrationTemperature1(), selected.ColorMatrix1(), selected.ForwardMatrix1(),
            negative.CameraCalibration1(), selected.HueSatDeltas1());
        if (selected.HasColorMatrix2()) {
            add(selected.CalibrationIlluminant2(), selected.IlluminantData2(),
                selected.CalibrationTemperature2(), selected.ColorMatrix2(),
                selected.ForwardMatrix2(), negative.CameraCalibration2(), selected.HueSatDeltas2());
        }
        if (selected.HasColorMatrix3()) {
            add(selected.CalibrationIlluminant3(), selected.IlluminantData3(),
                selected.CalibrationTemperature3(), selected.ColorMatrix3(),
                selected.ForwardMatrix3(), negative.CameraCalibration3(), selected.HueSatDeltas3());
        }
        result.look_table = table(selected.LookTable(), selected.LookTableEncoding(), look);
        result.tone_method = selected.ToneMethod();
        const auto &tone = selected.ToneCurve();
        if (tone.IsValid()) {
            curve.reserve(tone.fCoord.size());
            for (const auto &point : tone.fCoord) {
                curve.push_back({point.h, point.v});
            }
            result.tone_curve = Slice<std::array<double, 2>>::of(curve);
        }

        // CameraToPCS already includes adaptation. These all consume unbalanced camera samples.
        spec.SetWhiteXY(spec.NeutralToXY(dng_vector_3(1., 1., 1.)));
        result.unity = matrix(spec.CameraToPCS());
        spec.SetWhiteXY(D65_xy_coord());
        result.daylight = matrix(spec.CameraToPCS());
        if (neutral.Count() == 3) {
            require(neutral.MinEntry() > 0, "Invalid DNG as-shot neutral");
            result.has_neutral = true;
            spec.SetWhiteXY(spec.NeutralToXY(neutral));
        } else if (white_xy.IsValid()) {
            result.has_white_xy = true;
            result.white_xy[0] = white_xy.x;
            result.white_xy[1] = white_xy.y;
            spec.SetWhiteXY(white_xy);
        } else {
            return result;
        }
        result.as_shot = matrix(spec.CameraToPCS());
        const auto &camera_white = result.has_neutral ? neutral : spec.CameraWhite();
        for (uint32 i = 0; i < 3; ++i) {
            result.neutral[i] = camera_white[i];
        }
        return result;
    }
};
} // namespace antitone_dng
