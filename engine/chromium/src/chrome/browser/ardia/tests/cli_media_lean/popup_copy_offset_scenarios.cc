#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

namespace gfx {

class Vector2d {
 public:
  Vector2d(int x, int y) : x_(x), y_(y) {}
  int x() const { return x_; }
  int y() const { return y_; }
  bool operator==(const Vector2d& other) const {
    return x_ == other.x_ && y_ == other.y_;
  }

 private:
  int x_;
  int y_;
};

class Vector2dF {
 public:
  Vector2dF(float x, float y) : x_(x), y_(y) {}
  float x() const { return x_; }
  float y() const { return y_; }

 private:
  float x_;
  float y_;
};

class RectF {
 public:
  RectF(float x, float y, float width, float height)
      : x_(x), y_(y), width_(width), height_(height) {}
  float x() const { return x_; }
  float y() const { return y_; }
  float width() const { return width_; }
  float height() const { return height_; }

 private:
  float x_;
  float y_;
  float width_;
  float height_;
};

class Point {
 public:
  Point(int x, int y) : x_(x), y_(y) {}
  int x() const { return x_; }
  int y() const { return y_; }
  Vector2d OffsetFromOrigin() const { return Vector2d(x_, y_); }

 private:
  int x_;
  int y_;
};

class Size {
 public:
  Size() = default;
  Size(int width, int height) : width_(width), height_(height) {}
  int width() const { return width_; }
  int height() const { return height_; }
  bool IsEmpty() const { return width_ <= 0 || height_ <= 0; }

 private:
  int width_ = 0;
  int height_ = 0;
};

class Rect {
 public:
  Rect(int x, int y, int width, int height)
      : x_(x), y_(y), width_(width), height_(height) {}
  int x() const { return x_; }
  int y() const { return y_; }
  int width() const { return width_; }
  int height() const { return height_; }
  bool IsEmpty() const { return width_ <= 0 || height_ <= 0; }

 private:
  int x_;
  int y_;
  int width_;
  int height_;
};

inline Point ScaleToFlooredPoint(const Point& point, float x, float y) {
  return Point(static_cast<int>(std::floor(point.x() * x)),
               static_cast<int>(std::floor(point.y() * y)));
}

#include "rwhv_secondary_copy_offset_from_patch.inc"

}

namespace {

struct Popup {
  int x;
  int y;
  int width;
  int height;
};

gfx::Size MaxEdge(const gfx::Rect& source, float device_scale, int max_edge) {
  const float width = source.width() * device_scale;
  const float height = source.height() * device_scale;
  const float shrink = std::min(1.0f, max_edge / std::max(width, height));
  return gfx::Size(static_cast<int>(width * shrink),
                   static_cast<int>(height * shrink));
}

gfx::Vector2d WhereVizPutsThePopup(const gfx::Rect& source,
                                   const Popup& popup,
                                   const gfx::Size& output,
                                   float device_scale) {
  const int request_x = source.x() - popup.x;
  const int request_y = source.y() - popup.y;
  const int copied_x = std::clamp(request_x, 0, popup.width);
  const int copied_y = std::clamp(request_y, 0, popup.height);
  const float scale_x =
      output.IsEmpty() ? device_scale
                       : static_cast<float>(output.width()) / source.width();
  const float scale_y =
      output.IsEmpty() ? device_scale
                       : static_cast<float>(output.height()) / source.height();
  return gfx::Vector2d(
      static_cast<int>(std::floor((popup.x + copied_x - source.x()) * scale_x)),
      static_cast<int>(
          std::floor((popup.y + copied_y - source.y()) * scale_y)));
}

gfx::Vector2d UpstreamOffset(const Popup& popup, float device_scale) {
  return gfx::ScaleToFlooredPoint(gfx::Point(popup.x, popup.y), device_scale,
                                  device_scale)
      .OffsetFromOrigin();
}

void ExpectPlaced(const gfx::Rect& source,
                  const Popup& popup,
                  const gfx::Size& output,
                  float device_scale) {
  const gfx::Vector2d placed = gfx::ArdiaSecondaryCopyOffset(
      source, gfx::Point(popup.x, popup.y), output, device_scale);
  CHECK(placed == WhereVizPutsThePopup(source, popup, output, device_scale));
}

}

int main() {
  const Popup popup{300, 200, 240, 180};
  const float retina = 2.0f;

  const gfx::Rect clip(250, 150, 400, 300);
  const gfx::Size clipped_thumb = MaxEdge(clip, retina, 200);
  CHECK(clipped_thumb.width() == 200 && clipped_thumb.height() == 150);
  ExpectPlaced(clip, popup, clipped_thumb, retina);
  CHECK(gfx::ArdiaSecondaryCopyOffset(clip, gfx::Point(popup.x, popup.y),
                                      clipped_thumb, retina) ==
        gfx::Vector2d(25, 25));
  CHECK(!(UpstreamOffset(popup, retina) == gfx::Vector2d(25, 25)));

  const gfx::Rect inside_popup(350, 260, 400, 300);
  const gfx::Size inside_thumb = MaxEdge(inside_popup, retina, 200);
  ExpectPlaced(inside_popup, popup, inside_thumb, retina);
  CHECK(gfx::ArdiaSecondaryCopyOffset(inside_popup,
                                      gfx::Point(popup.x, popup.y),
                                      inside_thumb, retina) ==
        gfx::Vector2d(0, 0));

  const gfx::Rect whole(0, 0, 1000, 800);
  const gfx::Size whole_thumb = MaxEdge(whole, retina, 500);
  ExpectPlaced(whole, popup, whole_thumb, retina);
  CHECK(gfx::ArdiaSecondaryCopyOffset(whole, gfx::Point(popup.x, popup.y),
                                      whole_thumb, retina) ==
        gfx::Vector2d(150, 100));
  CHECK(!(UpstreamOffset(popup, retina) == gfx::Vector2d(150, 100)));

  const gfx::Size natural(2000, 1600);
  ExpectPlaced(whole, popup, natural, retina);
  ExpectPlaced(whole, popup, gfx::Size(), retina);
  CHECK(gfx::ArdiaSecondaryCopyOffset(whole, gfx::Point(popup.x, popup.y),
                                      gfx::Size(), retina) ==
        UpstreamOffset(popup, retina));

  const Popup straddling_clip{200, 100, 240, 180};
  ExpectPlaced(clip, straddling_clip, clipped_thumb, retina);
  const Popup above_view{-40, -30, 400, 300};
  ExpectPlaced(whole, above_view, whole_thumb, retina);

  const gfx::Rect unbounded(300, 200, 240, 180);
  const gfx::RectF clipped_dest =
      gfx::ArdiaSecondaryDestRect(clip, unbounded, clipped_thumb, retina);
  CHECK(clipped_dest.x() == 25 && clipped_dest.y() == 25);
  CHECK(clipped_dest.width() == 120 && clipped_dest.height() == 90);
  const gfx::RectF inside_dest = gfx::ArdiaSecondaryDestRect(
      inside_popup, unbounded, inside_thumb, retina);
  CHECK(inside_dest.x() == -25 && inside_dest.y() == -30);
  CHECK(inside_dest.width() == 120 && inside_dest.height() == 90);
  const gfx::RectF natural_dest =
      gfx::ArdiaSecondaryDestRect(whole, unbounded, gfx::Size(), retina);
  CHECK(natural_dest.x() == 600 && natural_dest.y() == 400);
  CHECK(natural_dest.width() == 480 && natural_dest.height() == 360);

  std::printf("popup copy offset scenarios passed\n");
  return 0;
}
