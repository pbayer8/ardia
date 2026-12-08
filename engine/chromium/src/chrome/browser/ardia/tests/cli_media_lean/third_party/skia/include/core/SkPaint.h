#pragma once
#include "third_party/skia/include/core/SkColor.h"
class SkPaint {
 public:
  enum Style { kFill_Style, kStroke_Style };
  void setStyle(Style s) { style_ = s; }
  Style style() const { return style_; }
  void setStrokeWidth(float w) { stroke_width_ = w; }
  float strokeWidth() const { return stroke_width_; }
  void setColor(SkColor c) { color_ = c; }
  SkColor color() const { return color_; }
  void setAntiAlias(bool) {}
 private:
  Style style_ = kFill_Style;
  float stroke_width_ = 1.0f;
  SkColor color_ = 0xFF000000u;
};
