// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_SOM_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_SOM_H_

#include <cstddef>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/types/expected.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_screenshot.h"
#include "content/public/browser/render_widget_host_view.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size.h"
#include "ui/gfx/geometry/size_f.h"

namespace content {
class WebContents;
}

namespace ardia {

inline constexpr size_t kMaxSomMarks = 150;
inline constexpr size_t kMaxScreenshotHashHex = 64;

struct SomMark {
  std::string ref;
  std::string label;
  gfx::RectF box;
};

struct EncodedScreenshot {
  bool unchanged = false;
  std::string data;
  std::string bitmap_hash;
};

struct RefreshedScreenshotGeometry {
  std::optional<gfx::RectF> ref_box;
  std::vector<PageSnapshotItem> som_items;
  uint64_t main_nav_seq = 0;
  gfx::SizeF viewport;
};

using ScreenshotGeometryDone = base::OnceCallback<void(
    base::expected<RefreshedScreenshotGeometry, std::string>)>;

base::ScopedClosureRunner RefreshScreenshotGeometry(
    content::WebContents* contents,
    const ScreenshotOptions& options,
    ScreenshotGeometryDone done);

bool RefreshedGeometryMatches(content::WebContents* contents,
                              const RefreshedScreenshotGeometry& refreshed,
                              const gfx::Size& view_size,
                              double zoom);

bool ValidScreenshotRef(std::string_view ref);

bool ValidScreenshotHash(std::string_view hash);

std::optional<gfx::RectF> ResolveScreenshotRefClip(
    content::WebContents* contents,
    std::string_view ref,
    const gfx::Size& view_size,
    double zoom,
    std::string* error);

std::vector<SomMark> ComputeSomMarks(const std::vector<PageSnapshotItem>& items,
                                     const gfx::Rect& source_dips,
                                     double zoom,
                                     const gfx::Size& output_pixels,
                                     size_t max_marks = kMaxSomMarks);

std::vector<SomMark> CollectTabSomMarks(content::WebContents* contents,
                                        const gfx::Rect& source_dips,
                                        const gfx::Size& view_size,
                                        double zoom,
                                        const gfx::Size& output_pixels,
                                        bool* stale = nullptr);

base::expected<SkBitmap, std::string> ApplySomOverlay(
    const SkBitmap& source,
    const std::vector<SomMark>& marks);

std::string ComputeBitmapHash(const SkBitmap& bitmap);

base::ListValue SerializeSomBoxes(const std::vector<SomMark>& marks);

base::expected<EncodedScreenshot, std::string> ProcessScreenshotBitmap(
    const SkBitmap& bitmap,
    ScreenshotFormat format,
    int quality,
    size_t max_encoded,
    bool draw_marks,
    const std::vector<SomMark>& marks,
    const std::string& if_hash_matches);

std::string CopyErrorText(content::CopyFromSurfaceError error);

base::DictValue BuildScreenshotReply(const EncodedScreenshot& result,
                                     const ScreenshotOptions& options,
                                     const std::vector<SomMark>& marks,
                                     int width,
                                     int height,
                                     bool hidden,
                                     bool fresh_frame);

std::optional<gfx::Rect> ResolveScreenshotSourceRect(
    content::WebContents* contents,
    const ScreenshotOptions& options,
    const gfx::Size& view_size,
    double zoom,
    std::string* error,
    const RefreshedScreenshotGeometry* refreshed = nullptr);

}

#endif
