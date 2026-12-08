#ifndef ARDIA_WIN_REGION_SHAPE_H_
#define ARDIA_WIN_REGION_SHAPE_H_

#include <algorithm>
#include <cmath>
#include <vector>

namespace ardia_win::region_shape {

struct Row {
  int left = 0;
  int top = 0;
  int right = 0;
  int bottom = 0;

  bool operator==(const Row&) const = default;
};

inline int FittedRadius(int width, int height, int radius) {
  if (width <= 0 || height <= 0 || radius <= 0) {
    return 0;
  }
  return std::min(radius, std::min(width, height) / 2);
}

inline int RowInset(int radius, int row) {
  if (radius <= 0 || row < 0 || row >= radius) {
    return 0;
  }
  const double r = static_cast<double>(radius);
  const double rise = r - (static_cast<double>(row) + 0.5);
  const double reach = std::sqrt(std::max(0.0, r * r - rise * rise));
  return std::clamp(static_cast<int>(std::ceil(r - reach - 0.5)), 0, radius);
}

inline std::vector<Row> RoundedRows(int left,
                                    int top,
                                    int right,
                                    int bottom,
                                    int radius) {
  std::vector<Row> rows;
  if (right <= left || bottom <= top) {
    return rows;
  }
  const int corner = FittedRadius(right - left, bottom - top, radius);
  rows.reserve(2 * static_cast<size_t>(corner) + 1);
  for (int row = 0; row < corner; ++row) {
    const int inset = RowInset(corner, row);
    rows.push_back({left + inset, top + row, right - inset, top + row + 1});
  }
  if (bottom - corner > top + corner) {
    rows.push_back({left, top + corner, right, bottom - corner});
  }
  for (int row = corner - 1; row >= 0; --row) {
    const int inset = RowInset(corner, row);
    rows.push_back(
        {left + inset, bottom - row - 1, right - inset, bottom - row});
  }
  return rows;
}

}

#endif
