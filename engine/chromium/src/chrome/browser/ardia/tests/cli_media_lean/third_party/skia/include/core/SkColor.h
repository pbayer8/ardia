#pragma once
#include <cstdint>
using SkColor = uint32_t;
inline constexpr SkColor SK_ColorWHITE = 0xFFFFFFFFu;
constexpr SkColor SkColorSetARGB(uint8_t a, uint8_t r, uint8_t g, uint8_t b) {
  return (static_cast<uint32_t>(a) << 24) | (static_cast<uint32_t>(r) << 16) |
         (static_cast<uint32_t>(g) << 8) | static_cast<uint32_t>(b);
}
