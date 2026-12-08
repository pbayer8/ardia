#pragma once
struct SkRect {
  float fLeft = 0;
  float fTop = 0;
  float fRight = 0;
  float fBottom = 0;
  static SkRect MakeXYWH(float x, float y, float w, float h) {
    return {x, y, x + w, y + h};
  }
};
