#include "ardia/win/region_shape.h"

#include <cassert>
#include <iostream>

namespace {

using namespace ardia_win::region_shape;

bool InsideCircle(int radius, int column, int row) {
  const double dx = radius - (column + 0.5);
  const double dy = radius - (row + 0.5);
  return dx * dx + dy * dy <= static_cast<double>(radius) * radius;
}

void TestEveryCornerPixelFollowsTheCircle() {
  for (int radius = 1; radius <= 40; ++radius) {
    for (int row = 0; row < radius; ++row) {
      const int inset = RowInset(radius, row);
      for (int column = 0; column < radius; ++column) {
        assert((column >= inset) == InsideCircle(radius, column, row));
      }
    }
  }
}

void TestInsetsNeverGrowTowardTheStraightEdge() {
  for (int radius = 1; radius <= 40; ++radius) {
    for (int row = 1; row < radius; ++row) {
      assert(RowInset(radius, row) <= RowInset(radius, row - 1));
    }
    assert(RowInset(radius, radius - 1) == 0);
  }
}

void TestTheRadiusFitsTheShape() {
  assert(FittedRadius(100, 40, 12) == 12);
  assert(FittedRadius(100, 10, 12) == 5);
  assert(FittedRadius(0, 10, 12) == 0);
  assert(FittedRadius(10, 10, 0) == 0);
  assert(FittedRadius(10, 10, -3) == 0);
}

void TestRowsAreSymmetricAndStayInsideTheBounds() {
  const std::vector<Row> rows = RoundedRows(10, 20, 110, 80, 12);
  assert(rows.size() == 25);
  for (size_t index = 0; index < rows.size(); ++index) {
    const Row& row = rows[index];
    const Row& mirror = rows[rows.size() - 1 - index];
    assert(row.left >= 10 && row.right <= 110);
    assert(row.top >= 20 && row.bottom <= 80);
    assert(row.left - 10 == 110 - row.right);
    assert(row.left == mirror.left && row.right == mirror.right);
    assert(row.top - 20 == 80 - mirror.bottom);
  }
  assert(rows.front().top == 20);
  assert(rows.back().bottom == 80);
  assert((rows[12] == Row{10, 32, 110, 68}));
}

void TestRowsCoverTheShapeWithoutGaps() {
  const std::vector<Row> rows = RoundedRows(0, 0, 30, 30, 15);
  int next = 0;
  for (const Row& row : rows) {
    assert(row.top == next);
    assert(row.bottom > row.top);
    next = row.bottom;
  }
  assert(next == 30);
}

void TestSquareAndEmptyShapes() {
  assert((RoundedRows(1, 2, 9, 7, 0) == std::vector<Row>{{1, 2, 9, 7}}));
  assert(RoundedRows(5, 5, 5, 9, 4).empty());
  assert(RoundedRows(5, 9, 8, 9, 4).empty());
}

}

int main() {
  TestEveryCornerPixelFollowsTheCircle();
  TestInsetsNeverGrowTowardTheStraightEdge();
  TestTheRadiusFitsTheShape();
  TestRowsAreSymmetricAndStayInsideTheBounds();
  TestRowsCoverTheShapeWithoutGaps();
  TestSquareAndEmptyShapes();
  std::cout << "region_shape_test: all assertions passed\n";
  return 0;
}
