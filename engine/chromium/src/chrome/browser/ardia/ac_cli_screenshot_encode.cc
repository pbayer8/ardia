// Copyright 2026 Ardia. Apache-2.0.

#include <cstdint>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/base64.h"
#include "chrome/browser/ardia/ac_cli_screenshot.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/jpeg_codec.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/codec/webp_codec.h"

namespace ardia {

const char* ScreenshotFormatName(ScreenshotFormat format) {
  switch (format) {
    case ScreenshotFormat::kPng:
      return "png";
    case ScreenshotFormat::kJpeg:
      return "jpeg";
    case ScreenshotFormat::kWebp:
      return "webp";
  }
  return "jpeg";
}

base::expected<std::string, std::string> EncodeScreenshot(
    const SkBitmap& bitmap,
    ScreenshotFormat format,
    int quality,
    size_t max_encoded) {
  std::optional<std::vector<uint8_t>> bytes;
  switch (format) {
    case ScreenshotFormat::kPng:
      bytes = gfx::PNGCodec::FastEncodeBGRASkBitmap(bitmap, true);
      break;
    case ScreenshotFormat::kJpeg:
      bytes = gfx::JPEGCodec::Encode(bitmap, quality);
      break;
    case ScreenshotFormat::kWebp: {
      const int method = quality >= 100 ? 0 : 2;
      bytes = gfx::WebpCodec::Encode(bitmap, quality, method);
      if (bytes && (bytes->size() + 2) / 3 * 4 > max_encoded && quality < 100) {
        if (auto smaller = gfx::WebpCodec::Encode(bitmap, quality, 3);
            smaller && smaller->size() < bytes->size()) {
          bytes = std::move(smaller);
        }
      }
      break;
    }
  }
  if (!bytes) {
    return base::unexpected("the screenshot couldn't be encoded");
  }
  if ((bytes->size() + 2) / 3 * 4 > max_encoded) {
    return base::unexpected(kScreenshotTooBig);
  }
  return base::ok(base::Base64Encode(*bytes));
}

}
