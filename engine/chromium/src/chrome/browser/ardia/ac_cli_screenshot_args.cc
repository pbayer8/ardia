// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_screenshot.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <optional>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/strings/string_util.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_screenshot_som.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "ui/gfx/geometry/size_conversions.h"

namespace ardia {
namespace {

constexpr int kMinMaxEdge = 64;
constexpr int kMaxSide = 8192;
constexpr size_t kMaxCliEncodedBytes = 960 * 1024;

std::optional<ScreenshotFormat> ParseScreenshotFormat(
    const std::string& format) {
  if (format == "png") {
    return ScreenshotFormat::kPng;
  }
  if (format == "jpeg") {
    return ScreenshotFormat::kJpeg;
  }
  if (format == "webp") {
    return ScreenshotFormat::kWebp;
  }
  return std::nullopt;
}

std::optional<int> WholeInt(const base::Value* value, int min, int max) {
  if (!value) {
    return std::nullopt;
  }
  int parsed = 0;
  if (value->is_int()) {
    parsed = value->GetInt();
  } else if (value->is_double()) {
    const double number = value->GetDouble();
    if (!std::isfinite(number) || std::trunc(number) != number ||
        number < min || number > max) {
      return std::nullopt;
    }
    parsed = static_cast<int>(number);
  } else {
    return std::nullopt;
  }
  return (parsed >= min && parsed <= max) ? std::optional<int>(parsed)
                                          : std::nullopt;
}

std::optional<gfx::RectF> ClipFrom(const base::DictValue* clip) {
  if (!clip) {
    return std::nullopt;
  }
  const std::optional<double> x = clip->FindDouble("x");
  const std::optional<double> y = clip->FindDouble("y");
  const std::optional<double> width = clip->FindDouble("width");
  const std::optional<double> height = clip->FindDouble("height");
  if (!x || !y || !width || !height || !std::isfinite(*x) ||
      !std::isfinite(*y) || !std::isfinite(*width) || !std::isfinite(*height) ||
      *width <= 0 || *height <= 0 || *width > 1e5 || *height > 1e5 ||
      std::abs(*x) > 1e6 || std::abs(*y) > 1e6) {
    return std::nullopt;
  }
  return gfx::RectF(*x, *y, *width, *height);
}

}

gfx::Size ComputeScreenshotOutputSize(gfx::Size source,
                                      float scale,
                                      int max_edge) {
  gfx::Size output =
      gfx::ToCeiledSize(gfx::ScaleSize(gfx::SizeF(source), scale));
  if (max_edge > 0) {
    const int width = output.width();
    const int height = output.height();
    const int longest = std::max(width, height);
    if (longest > max_edge) {
      if (width >= height) {
        const int scaled_height = std::max(
            1, static_cast<int>(static_cast<int64_t>(height) * max_edge /
                                width));
        output = gfx::Size(max_edge, scaled_height);
      } else {
        const int scaled_width = std::max(
            1, static_cast<int>(static_cast<int64_t>(width) * max_edge /
                                height));
        output = gfx::Size(scaled_width, max_edge);
      }
    }
  }
  if (output.width() > kMaxSide || output.height() > kMaxSide ||
      static_cast<int64_t>(output.width()) * output.height() > kMaxScreenshotPixels) {
    const double shrink = std::min(
        {static_cast<double>(kMaxSide) / output.width(),
         static_cast<double>(kMaxSide) / output.height(),
         std::sqrt(static_cast<double>(kMaxScreenshotPixels) /
                   (static_cast<double>(output.width()) * output.height()))});
    output = gfx::ToFlooredSize(gfx::ScaleSize(gfx::SizeF(output), shrink));
  }
  output.SetToMax(gfx::Size(1, 1));
  return output;
}

int64_t ScreenshotReservationBytes(gfx::Size output) {
  return static_cast<int64_t>(output.width()) * output.height() *
         kScreenshotBytesPerPixel;
}

bool TabDrawsOnScreen(content::WebContents* contents) {
  return contents && !contents->IsBeingDestroyed() &&
         contents->GetVisibility() == content::Visibility::VISIBLE;
}

std::optional<ScreenshotOptions> ScreenshotOptionsFromCdp(
    const base::DictValue& params) {
  ScreenshotOptions options;
  if (const base::Value* format = params.Find("format")) {
    if (!format->is_string()) {
      return std::nullopt;
    }
    std::optional<ScreenshotFormat> parsed =
        ParseScreenshotFormat(format->GetString());
    if (!parsed) {
      return std::nullopt;
    }
    options.format = *parsed;
  } else {
    options.format = ScreenshotFormat::kPng;
  }
  if (const base::Value* beyond = params.Find("captureBeyondViewport")) {
    if (!beyond->is_bool() || beyond->GetBool()) {
      return std::nullopt;
    }
  }
  if (const base::Value* from_surface = params.Find("fromSurface")) {
    if (!from_surface->is_bool() || !from_surface->GetBool()) {
      return std::nullopt;
    }
  }
  options.clip_in_dips = true;
  if (const base::Value* quality = params.Find("quality")) {
    std::optional<int> parsed = WholeInt(quality, 0, 100);
    if (!parsed) {
      return std::nullopt;
    }
    options.quality = *parsed;
  } else {
    options.quality = 80;
  }
  if (const base::Value* clip_val = params.Find("clip")) {
    if (!clip_val->is_dict()) {
      return std::nullopt;
    }
    const base::DictValue& clip = clip_val->GetDict();
    options.clip = ClipFrom(&clip);
    if (!options.clip) {
      return std::nullopt;
    }
    if (const base::Value* scale_val = clip.Find("scale")) {
      if (!(scale_val->is_int() || scale_val->is_double())) {
        return std::nullopt;
      }
      const double scale = scale_val->GetDouble();
      if (!std::isfinite(scale) || scale <= 0 || scale > 4) {
        return std::nullopt;
      }
      options.scale = scale;
    }
  }
  if (const base::Value* ref = params.Find("ref")) {
    if (!ref->is_string() || options.clip ||
        !ValidScreenshotRef(ref->GetString())) {
      return std::nullopt;
    }
    const std::string& raw = ref->GetString();
    options.ref = raw.starts_with('@') ? raw.substr(1) : raw;
    options.clip_in_dips = false;
  }
  if (const base::Value* marks = params.Find("marks")) {
    if (!marks->is_bool()) {
      return std::nullopt;
    }
    options.marks = marks->GetBool();
  }
  if (const base::Value* hash = params.Find("ifHashMatches")) {
    if (!hash->is_string() || !ValidScreenshotHash(hash->GetString())) {
      return std::nullopt;
    }
    options.if_hash_matches = base::ToLowerASCII(hash->GetString());
  }
  return options;
}

std::optional<ScreenshotOptions> ScreenshotOptionsFromArgs(
    const base::DictValue& args,
    std::string* error) {
  ScreenshotOptions options;
  if (const base::Value* format = args.Find("format")) {
    if (!format->is_string()) {
      *error = "format must be png, jpeg or webp";
      return std::nullopt;
    }
    std::optional<ScreenshotFormat> parsed =
        ParseScreenshotFormat(format->GetString());
    if (!parsed) {
      *error = "format must be png, jpeg or webp";
      return std::nullopt;
    }
    options.format = *parsed;
  } else {
    options.format = ScreenshotFormat::kJpeg;
  }
  if (const base::Value* quality = args.Find("quality")) {
    std::optional<int> parsed = WholeInt(quality, 1, 100);
    if (!parsed) {
      *error = "quality must be 1 to 100";
      return std::nullopt;
    }
    options.quality = *parsed;
  } else {
    options.quality = 80;
  }
  if (const base::Value* clip = args.Find("clip")) {
    if (!clip->is_dict()) {
      *error = "clip must be {x, y, width, height} in CSS pixels";
      return std::nullopt;
    }
    options.clip = ClipFrom(&clip->GetDict());
    if (!options.clip) {
      *error = "clip must be {x, y, width, height} in CSS pixels";
      return std::nullopt;
    }
  }
  if (const base::Value* ref = args.Find("ref")) {
    if (!ref->is_string() || !ValidScreenshotRef(ref->GetString())) {
      *error = "ref must look like e12 or @e12";
      return std::nullopt;
    }
    if (options.clip) {
      *error = "give clip or ref, not both";
      return std::nullopt;
    }
    const std::string& raw_ref = ref->GetString();
    options.ref = raw_ref.starts_with('@') ? raw_ref.substr(1) : raw_ref;
  }
  if (const base::Value* marks = args.Find("marks")) {
    if (!marks->is_bool()) {
      *error = "marks must be true or false";
      return std::nullopt;
    }
    options.marks = marks->GetBool();
  }
  if (const base::Value* hash = args.Find("ifHashMatches")) {
    if (!hash->is_string() || !ValidScreenshotHash(hash->GetString())) {
      *error = "ifHashMatches must be a hex hash";
      return std::nullopt;
    }
    options.if_hash_matches = base::ToLowerASCII(hash->GetString());
  }
  if (const base::Value* scale = args.Find("scale")) {
    if (!(scale->is_int() || scale->is_double())) {
      *error = "scale must be 0.1 to 4";
      return std::nullopt;
    }
    const double number = scale->GetDouble();
    if (!std::isfinite(number) || number < 0.1 || number > 4) {
      *error = "scale must be 0.1 to 4";
      return std::nullopt;
    }
    options.scale = number;
  } else {
    options.scale = 1.0;
  }
  if (const base::Value* max_edge = args.Find("maxEdge")) {
    std::optional<int> parsed = WholeInt(max_edge, kMinMaxEdge, kMaxSide);
    if (!parsed) {
      *error = "maxEdge must be an integer from 64 to 8192";
      return std::nullopt;
    }
    options.max_edge = *parsed;
  }
  if (const base::Value* fresh_frame = args.Find("freshFrame")) {
    if (!fresh_frame->is_bool()) {
      *error = "freshFrame must be true or false";
      return std::nullopt;
    }
    options.fresh_frame = fresh_frame->GetBool();
  }
  if (const base::Value* owner = args.Find("owner")) {
    if (!owner->is_string() || !ValidCliOwner(owner->GetString())) {
      *error = "bad owner";
      return std::nullopt;
    }
    options.owner = owner->GetString();
  }
  options.max_encoded_bytes = kMaxCliEncodedBytes;
  return options;
}

}

AC_ARGS_CALL(ac_cli_screenshot) {
  ardia::Reply out = call.TakeReply();
  std::optional<int> tab = call.args().FindInt("tab");
  content::WebContents* contents = tab ? ardia::TabWithId(*tab) : nullptr;
  if (std::optional<std::string> refused = ardia::CliTabRefusal(contents)) {
    return out.Error(*refused);
  }
  std::string error;
  std::optional<ardia::ScreenshotOptions> options =
      ardia::ScreenshotOptionsFromArgs(call.args(), &error);
  if (!options) {
    return out.Error(error);
  }
  ardia::CaptureTabScreenshot(
      contents, std::move(*options),
      base::BindOnce(
          [](ardia::Reply out,
             base::expected<base::DictValue, std::string> outcome) {
            if (!outcome.has_value()) {
              return out.Error(outcome.error());
            }
            out.Send(std::move(outcome.value()));
          },
          std::move(out)));
}
