// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_screenshot_som.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/hash/hash.h"
#include "base/strings/strcat.h"
#include "base/strings/stringprintf.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "content/public/browser/web_contents.h"
#include "third_party/skia/include/core/SkCanvas.h"
#include "third_party/skia/include/core/SkColor.h"
#include "third_party/skia/include/core/SkPaint.h"
#include "third_party/skia/include/core/SkRect.h"
#include "ui/gfx/geometry/rect_conversions.h"

namespace ardia {
namespace {

constexpr std::array<SkColor, 6> kMarkPalette = {{
    SkColorSetARGB(255, 229, 57, 53),
    SkColorSetARGB(255, 30, 136, 229),
    SkColorSetARGB(255, 46, 125, 50),
    SkColorSetARGB(255, 239, 108, 0),
    SkColorSetARGB(255, 142, 36, 170),
    SkColorSetARGB(255, 0, 131, 143),
}};

constexpr std::array<std::array<uint8_t, 7>, 10> kDigitGlyphs = {{
    {0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E},
    {0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E},
    {0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F},
    {0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E},
    {0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02},
    {0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E},
    {0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E},
    {0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08},
    {0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E},
    {0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C},
}};

double RoundTenth(double value) {
  return std::round(value * 10.0) / 10.0;
}

std::string LabelFromRef(std::string_view ref) {
  if (!ref.empty() && ref[0] == '@') {
    ref.remove_prefix(1);
  }
  if (!ref.empty() && ref[0] == 'e') {
    ref.remove_prefix(1);
  }
  std::string digits;
  for (char c : ref) {
    if (c >= '0' && c <= '9') {
      digits.push_back(c);
    }
  }
  return digits.empty() ? std::string("0") : digits;
}

void DrawDigit(SkCanvas* canvas,
               int digit,
               float x,
               float y,
               float pixel,
               const SkPaint& paint) {
  if (digit < 0 || digit > 9) {
    return;
  }
  const auto& rows = kDigitGlyphs[static_cast<size_t>(digit)];
  for (int r = 0; r < 7; ++r) {
    const uint8_t bits = rows[static_cast<size_t>(r)];
    for (int c = 0; c < 5; ++c) {
      if ((bits & (1u << (4 - c))) != 0) {
        canvas->drawRect(
            SkRect::MakeXYWH(x + c * pixel, y + r * pixel, pixel, pixel),
            paint);
      }
    }
  }
}

}

bool ValidScreenshotRef(std::string_view ref) {
  if (!ref.empty() && ref[0] == '@') {
    ref.remove_prefix(1);
  }
  if (ref.size() < 2 || ref.size() > 10 || ref[0] != 'e' || ref[1] == '0') {
    return false;
  }
  for (size_t i = 1; i < ref.size(); ++i) {
    if (ref[i] < '0' || ref[i] > '9') {
      return false;
    }
  }
  return true;
}

bool ValidScreenshotHash(std::string_view hash) {
  if (hash.empty() || hash.size() > kMaxScreenshotHashHex) {
    return false;
  }
  for (char c : hash) {
    const bool hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') ||
                     (c >= 'A' && c <= 'F');
    if (!hex) {
      return false;
    }
  }
  return true;
}

bool ViewportMatchesView(const gfx::SizeF& snapshot_viewport,
                         const gfx::Size& view_size,
                         double zoom) {
  if (view_size.IsEmpty() || !(zoom > 0.0) || snapshot_viewport.IsEmpty()) {
    return true;
  }
  constexpr double kMaxClassicScrollbarCssPx = 24.0;
  const double css_w = view_size.width() / zoom;
  const double css_h = view_size.height() / zoom;
  const double dw = css_w - snapshot_viewport.width();
  const double dh = css_h - snapshot_viewport.height();
  return dw >= -2.0 && dw <= kMaxClassicScrollbarCssPx &&
         dh >= -2.0 && dh <= kMaxClassicScrollbarCssPx;
}

bool SnapshotGeometryFresh(content::WebContents* contents,
                           const gfx::Size& view_size,
                           double zoom) {
  const PageDeltaCache* cache = PageDeltaCache::FromWebContents(contents);
  const PageSnapshotRecord* latest = cache ? cache->latest_geometry() : nullptr;
  if (!latest) {
    return true;
  }
  if (latest->main_nav_seq != RefStore::MainNavSeqOf(contents)) {
    return false;
  }
  return ViewportMatchesView(latest->viewport, view_size, zoom);
}

std::optional<gfx::RectF> ResolveScreenshotRefClip(
    content::WebContents* contents,
    std::string_view ref,
    const gfx::Size& view_size,
    double zoom,
    std::string* error) {
  if (!contents || contents->IsBeingDestroyed()) {
    *error = "the tab is gone";
    return std::nullopt;
  }
  if (!ValidScreenshotRef(ref)) {
    *error = "ref must look like e12 or @e12";
    return std::nullopt;
  }
  if (!SnapshotGeometryFresh(contents, view_size, zoom)) {
    *error = "ref geometry is stale; take a new snapshot";
    return std::nullopt;
  }
  const RefStore* store = RefStore::FromWebContents(contents);
  if (!store) {
    *error = base::StrCat({"unknown ref ", ClippedUtf8(std::string(ref), 32),
                           "; take a new snapshot"});
    return std::nullopt;
  }
  std::optional<gfx::RectF> box = store->LookupBox(ref);
  if (!box || box->IsEmpty()) {
    *error = base::StrCat({"unknown ref ", ClippedUtf8(std::string(ref), 32),
                           "; take a new snapshot"});
    return std::nullopt;
  }
  return box;
}

std::vector<SomMark> ComputeSomMarks(const std::vector<PageSnapshotItem>& items,
                                     const gfx::Rect& source_dips,
                                     double zoom,
                                     const gfx::Size& output_pixels,
                                     size_t max_marks) {
  std::vector<SomMark> out;
  if (source_dips.IsEmpty() || output_pixels.IsEmpty() || !(zoom > 0.0) ||
      max_marks == 0) {
    return out;
  }
  const double sx =
      static_cast<double>(output_pixels.width()) / source_dips.width();
  const double sy =
      static_cast<double>(output_pixels.height()) / source_dips.height();
  const gfx::RectF crop(static_cast<float>(source_dips.x()),
                        static_cast<float>(source_dips.y()),
                        static_cast<float>(source_dips.width()),
                        static_cast<float>(source_dips.height()));
  out.reserve(std::min(items.size(), max_marks));
  for (const PageSnapshotItem& item : items) {
    if (out.size() >= max_marks) {
      break;
    }
    if (!item.interactive || item.offscreen || item.ref.empty()) {
      continue;
    }
    gfx::RectF dip = item.visible.IsEmpty() ? item.box : item.visible;
    if (dip.IsEmpty()) {
      continue;
    }
    dip.Scale(static_cast<float>(zoom));
    dip.Intersect(crop);
    if (dip.width() < 1.0f || dip.height() < 1.0f) {
      continue;
    }
    const float rel_x = dip.x() - crop.x();
    const float rel_y = dip.y() - crop.y();
    const float out_x =
        std::clamp(static_cast<float>(rel_x * sx), 0.0f,
                   static_cast<float>(output_pixels.width()));
    const float out_y =
        std::clamp(static_cast<float>(rel_y * sy), 0.0f,
                   static_cast<float>(output_pixels.height()));
    const float out_w =
        std::clamp(static_cast<float>(dip.width() * sx), 0.0f,
                   static_cast<float>(output_pixels.width()) - out_x);
    const float out_h =
        std::clamp(static_cast<float>(dip.height() * sy), 0.0f,
                   static_cast<float>(output_pixels.height()) - out_y);
    if (out_w < 2.0f || out_h < 2.0f) {
      continue;
    }
    SomMark mark;
    mark.ref = item.ref;
    mark.label = LabelFromRef(item.ref);
    mark.box = gfx::RectF(out_x, out_y, out_w, out_h);
    out.push_back(std::move(mark));
  }
  return out;
}

std::vector<SomMark> CollectTabSomMarks(content::WebContents* contents,
                                        const gfx::Rect& source_dips,
                                        const gfx::Size& view_size,
                                        double zoom,
                                        const gfx::Size& output_pixels,
                                        bool* stale) {
  const bool fresh = SnapshotGeometryFresh(contents, view_size, zoom);
  if (stale) {
    *stale = !fresh;
  }
  if (!fresh) {
    return {};
  }
  return ComputeSomMarks(PageDeltaCache::LatestVisibleInteractiveOf(contents),
                         source_dips, zoom, output_pixels, kMaxSomMarks);
}

base::expected<SkBitmap, std::string> ApplySomOverlay(
    const SkBitmap& source,
    const std::vector<SomMark>& marks) {
  if (source.drawsNothing() || marks.empty()) {
    return source;
  }
  SkBitmap copy;
  if (!copy.tryAllocPixels(source.info())) {
    return base::unexpected("failed to allocate screenshot overlay bitmap");
  }
  if (!source.readPixels(copy.info(), copy.getPixels(), copy.rowBytes(), 0,
                         0)) {
    return base::unexpected("failed to copy screenshot pixels for overlay");
  }
  SkCanvas canvas(copy);
  const float img_w = static_cast<float>(copy.width());
  const float img_h = static_cast<float>(copy.height());
  const float pixel = img_w >= 640.0f ? 2.0f : 1.0f;
  const float glyph_w = 5.0f * pixel;
  const float glyph_h = 7.0f * pixel;
  const float gap = pixel;
  const float pad_x = 3.0f * pixel;
  const float pad_y = 2.0f * pixel;

  SkPaint halo_paint;
  halo_paint.setStyle(SkPaint::kStroke_Style);
  halo_paint.setStrokeWidth(4.0f);
  halo_paint.setColor(SkColorSetARGB(220, 255, 255, 255));
  halo_paint.setAntiAlias(false);

  SkPaint border_paint;
  border_paint.setStyle(SkPaint::kStroke_Style);
  border_paint.setStrokeWidth(2.0f);
  border_paint.setAntiAlias(false);

  SkPaint pill_fill;
  pill_fill.setStyle(SkPaint::kFill_Style);
  pill_fill.setAntiAlias(false);

  SkPaint pill_border;
  pill_border.setStyle(SkPaint::kStroke_Style);
  pill_border.setStrokeWidth(1.0f);
  pill_border.setColor(SK_ColorWHITE);
  pill_border.setAntiAlias(false);

  SkPaint glyph_paint;
  glyph_paint.setStyle(SkPaint::kFill_Style);
  glyph_paint.setColor(SK_ColorWHITE);
  glyph_paint.setAntiAlias(false);

  for (size_t i = 0; i < marks.size(); ++i) {
    const SomMark& mark = marks[i];
    const SkColor color = kMarkPalette[i % kMarkPalette.size()];
    const SkRect box = SkRect::MakeXYWH(mark.box.x(), mark.box.y(),
                                        mark.box.width(), mark.box.height());
    canvas.drawRect(box, halo_paint);
    border_paint.setColor(color);
    canvas.drawRect(box, border_paint);

    const size_t digits = std::min<size_t>(mark.label.size(), 9);
    const float label_w =
        digits * glyph_w + (digits > 1 ? (digits - 1) * gap : 0.0f);
    const float pill_w = label_w + 2.0f * pad_x;
    const float pill_h = glyph_h + 2.0f * pad_y;
    const float pill_x =
        std::clamp(mark.box.x(), 0.0f, std::max(0.0f, img_w - pill_w));
    const float preferred_y =
        mark.box.y() >= pill_h ? mark.box.y() - pill_h : mark.box.y();
    const float pill_y =
        std::clamp(preferred_y, 0.0f, std::max(0.0f, img_h - pill_h));

    const SkRect pill = SkRect::MakeXYWH(pill_x, pill_y, pill_w, pill_h);
    pill_fill.setColor(color);
    canvas.drawRect(pill, pill_fill);
    canvas.drawRect(pill, pill_border);

    float cursor_x = pill_x + pad_x;
    const float cursor_y = pill_y + pad_y;
    for (size_t d = 0; d < digits; ++d) {
      DrawDigit(&canvas, mark.label[d] - '0', cursor_x, cursor_y, pixel,
                glyph_paint);
      cursor_x += glyph_w + gap;
    }
  }
  return copy;
}

std::string ComputeBitmapHash(const SkBitmap& bitmap) {
  if (bitmap.drawsNothing()) {
    return std::string();
  }
  const uint32_t dims[3] = {static_cast<uint32_t>(bitmap.width()),
                            static_cast<uint32_t>(bitmap.height()),
                            static_cast<uint32_t>(bitmap.bytesPerPixel())};
  uint64_t h1 = base::FastHash(base::span<const uint8_t>(
      reinterpret_cast<const uint8_t*>(dims), sizeof(dims)));
  uint64_t h2 = h1 ^ 0x9e3779b97f4a7c15ULL;
  const uint8_t* base_ptr = static_cast<const uint8_t*>(bitmap.getPixels());
  const size_t row_len =
      static_cast<size_t>(bitmap.width()) * bitmap.bytesPerPixel();
  const size_t stride = bitmap.rowBytes();
  if (base_ptr && row_len > 0 && stride >= row_len) {
    for (int y = 0; y < bitmap.height(); ++y) {
      const uint64_t row_hash = base::FastHash(base::span<const uint8_t>(
          base_ptr + static_cast<size_t>(y) * stride, row_len));
      const uint64_t mix1[2] = {h1, row_hash};
      const uint64_t mix2[2] = {h2, row_hash ^ static_cast<uint64_t>(y + 1)};
      h1 = base::FastHash(base::span<const uint8_t>(
          reinterpret_cast<const uint8_t*>(mix1), sizeof(mix1)));
      h2 = base::FastHash(base::span<const uint8_t>(
          reinterpret_cast<const uint8_t*>(mix2), sizeof(mix2)));
    }
  }
  return base::StringPrintf("%016llx%016llx",
                            static_cast<unsigned long long>(h1),
                            static_cast<unsigned long long>(h2));
}

base::ListValue SerializeSomBoxes(const std::vector<SomMark>& marks) {
  base::ListValue out;
  for (const SomMark& mark : marks) {
    out.Append(base::DictValue()
                   .Set("ref", mark.ref)
                   .Set("x", RoundTenth(mark.box.x()))
                   .Set("y", RoundTenth(mark.box.y()))
                   .Set("width", RoundTenth(mark.box.width()))
                   .Set("height", RoundTenth(mark.box.height())));
  }
  return out;
}

base::expected<EncodedScreenshot, std::string> ProcessScreenshotBitmap(
    const SkBitmap& bitmap,
    ScreenshotFormat format,
    int quality,
    size_t max_encoded,
    bool draw_marks,
    const std::vector<SomMark>& marks,
    const std::string& if_hash_matches) {
  SkBitmap processed = bitmap;
  if (draw_marks && !marks.empty()) {
    auto overlaid = ApplySomOverlay(bitmap, marks);
    if (!overlaid.has_value()) {
      return base::unexpected(std::move(overlaid.error()));
    }
    processed = std::move(*overlaid);
  }
  const std::string hash = ComputeBitmapHash(processed);
  if (!if_hash_matches.empty() && !hash.empty() && hash == if_hash_matches) {
    EncodedScreenshot out;
    out.unchanged = true;
    out.bitmap_hash = hash;
    return out;
  }
  base::expected<std::string, std::string> encoded =
      EncodeScreenshot(processed, format, quality, max_encoded);
  if (!encoded.has_value()) {
    return base::unexpected(std::move(encoded.error()));
  }
  EncodedScreenshot out;
  out.unchanged = false;
  out.data = std::move(*encoded);
  out.bitmap_hash = hash;
  return out;
}

std::string CopyErrorText(content::CopyFromSurfaceError error) {
  switch (error) {
    case content::CopyFromSurfaceError::kNotImplemented:
      return "not-implemented";
    case content::CopyFromSurfaceError::kFrameGone:
      return "frame-gone";
    case content::CopyFromSurfaceError::kTimeout:
      return "timeout";
    case content::CopyFromSurfaceError::kEmbeddingTokenChanged:
      return "embedding-changed";
    case content::CopyFromSurfaceError::kVizSentEmptyBitmap:
      return "empty-bitmap";
    case content::CopyFromSurfaceError::kUnknownVizError:
    case content::CopyFromSurfaceError::kUnknown:
      return "unknown";
  }
  return "unknown";
}

base::DictValue BuildScreenshotReply(const EncodedScreenshot& result,
                                     const ScreenshotOptions& options,
                                     const std::vector<SomMark>& marks,
                                     int width,
                                     int height,
                                     bool hidden,
                                     bool fresh_frame) {
  base::DictValue out;
  if (!result.bitmap_hash.empty()) {
    out.Set("bitmapHash", result.bitmap_hash);
    out.Set("hash", result.bitmap_hash);
  }
  out.Set("width", width);
  out.Set("height", height);
  out.Set("hidden", hidden);
  out.Set("freshFrame", fresh_frame);
  if (options.marks) {
    ++CliCounts().screenshots_som;
    out.Set("boxes", SerializeSomBoxes(marks));
  }
  if (result.unchanged) {
    ++CliCounts().screenshots_unchanged;
    out.Set("unchanged", true);
  } else {
    out.Set("data", result.data);
    out.Set("format", ScreenshotFormatName(options.format));
  }
  return out;
}

bool RefreshedGeometryMatches(content::WebContents* contents,
                              const RefreshedScreenshotGeometry& refreshed,
                              const gfx::Size& view_size,
                              double zoom) {
  if (refreshed.main_nav_seq != RefStore::MainNavSeqOf(contents)) {
    return false;
  }
  return ViewportMatchesView(refreshed.viewport, view_size, zoom);
}

std::optional<gfx::Rect> ResolveScreenshotSourceRect(
    content::WebContents* contents,
    const ScreenshotOptions& options,
    const gfx::Size& view_size,
    double zoom,
    std::string* error,
    const RefreshedScreenshotGeometry* refreshed) {
  gfx::Rect source(view_size);
  std::optional<gfx::RectF> clip = options.clip;
  bool clip_in_dips = options.clip_in_dips;
  if (!clip && !options.ref.empty()) {
    if (refreshed) {
      if (!RefreshedGeometryMatches(contents, *refreshed, view_size, zoom)) {
        *error = "ref geometry is stale; take a new snapshot";
        return std::nullopt;
      }
      if (!refreshed->ref_box || refreshed->ref_box->IsEmpty()) {
        *error = "ref is no longer visible on the page; take a new snapshot";
        return std::nullopt;
      }
      clip = *refreshed->ref_box;
    } else {
      clip = ResolveScreenshotRefClip(contents, options.ref, view_size, zoom,
                                      error);
      if (!clip) {
        return std::nullopt;
      }
    }
    clip_in_dips = false;
    ++CliCounts().screenshots_ref_crop;
  }
  if (clip) {
    gfx::RectF dip = *clip;
    if (!clip_in_dips) {
      dip.Scale(static_cast<float>(zoom));
    }
    source = gfx::ToEnclosingRect(dip);
    source.Intersect(gfx::Rect(view_size));
    if (source.IsEmpty()) {
      *error = "the clip is outside the visible page";
      return std::nullopt;
    }
  }
  return source;
}

}
