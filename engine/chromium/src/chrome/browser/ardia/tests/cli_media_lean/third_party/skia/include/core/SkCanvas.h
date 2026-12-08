#pragma once
#include <algorithm>
#include <cmath>
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkPaint.h"
#include "third_party/skia/include/core/SkRect.h"

class SkCanvas {
 public:
  explicit SkCanvas(SkBitmap& bitmap) : bitmap_(bitmap) {}
  void drawRect(const SkRect& rect, const SkPaint& paint) {
    if (bitmap_.drawsNothing() || bitmap_.pixels.empty()) return;
    const int x0 = std::clamp(static_cast<int>(std::floor(rect.fLeft)), 0, bitmap_.w);
    const int y0 = std::clamp(static_cast<int>(std::floor(rect.fTop)), 0, bitmap_.h);
    const int x1 = std::clamp(static_cast<int>(std::ceil(rect.fRight)), 0, bitmap_.w);
    const int y1 = std::clamp(static_cast<int>(std::ceil(rect.fBottom)), 0, bitmap_.h);
    const uint32_t color = paint.color();
    if (paint.style() == SkPaint::kFill_Style) {
      for (int y = y0; y < y1; ++y) {
        for (int x = x0; x < x1; ++x) {
          bitmap_.pixels[static_cast<size_t>(y) * bitmap_.w + x] = color;
        }
      }
      return;
    }
    const int t = std::max(1, static_cast<int>(std::round(paint.strokeWidth())));
    for (int y = y0; y < y1; ++y) {
      for (int x = x0; x < x1; ++x) {
        const bool edge = (x - x0 < t) || (x1 - 1 - x < t) || (y - y0 < t) || (y1 - 1 - y < t);
        if (edge) {
          bitmap_.pixels[static_cast<size_t>(y) * bitmap_.w + x] = color;
        }
      }
    }
  }
 private:
  SkBitmap& bitmap_;
};
