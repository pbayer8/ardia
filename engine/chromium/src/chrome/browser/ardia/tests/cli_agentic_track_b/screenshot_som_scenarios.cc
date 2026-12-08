#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "chrome/browser/ardia/ac_cli_screenshot.h"
#include "chrome/browser/ardia/ac_cli_screenshot_som.h"
#include "chrome/browser/ardia/ac_cli_visible_tabs.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"

namespace ardia {

EngineCliCounts& CliCounts() {
  static EngineCliCounts c;
  return c;
}
base::DictValue EngineCliTotals() { return base::DictValue(); }
int RegisterCliOp(std::string_view, base::OnceClosure) { return 1; }
void FinishCliOp(int) {}
int CancelCliOps(std::string_view) { return 0; }
int CancelAllCliOps() { return 0; }
std::optional<std::string> CliTabRefusal(content::WebContents*) { return std::nullopt; }
bool CliFrameRefused(content::RenderFrameHost*) { return false; }
bool CliAnyFrameRefused(content::WebContents*) { return false; }
bool CliShowsLocalFile(content::WebContents*) { return false; }
bool CliRefusedUrl(const GURL&) { return false; }
bool CliPluginRefusedUrl(const GURL&) { return false; }
bool CliShowsPluginRefusedUrl(content::WebContents*) { return false; }
bool CliRemoteDebuggingAllowed() { return true; }
bool ValidCliOwner(std::string_view) { return true; }
CliPolicyWatch::CliPolicyWatch(content::WebContents*, base::RepeatingClosure changed)
    : changed_(std::move(changed)) {}
CliPolicyWatch::~CliPolicyWatch() = default;
void CliPolicyWatch::Changed() {}
void CliPolicyWatch::MatcherInstalled() {}
void CliPolicyWatch::Settled() {}
base::ScopedClosureRunner KeepTabVisible(content::WebContents*) {
  return base::ScopedClosureRunner();
}

static std::function<base::expected<RefreshedScreenshotGeometry, std::string>(
    content::WebContents*,
    const ScreenshotOptions&)>
    g_refresh_geometry;

base::ScopedClosureRunner RefreshScreenshotGeometry(
    content::WebContents* contents,
    const ScreenshotOptions& options,
    ScreenshotGeometryDone done) {
  if (g_refresh_geometry) {
    std::move(done).Run(g_refresh_geometry(contents, options));
    return base::ScopedClosureRunner();
  }
  RefreshedScreenshotGeometry geo;
  geo.main_nav_seq = RefStore::MainNavSeqOf(contents);
  if (const PageDeltaCache* cache = PageDeltaCache::FromWebContents(contents)) {
    if (const PageSnapshotRecord* latest = cache->latest()) {
      geo.viewport = latest->viewport;
    }
  }
  if (!options.ref.empty()) {
    if (const RefStore* store = RefStore::FromWebContents(contents)) {
      geo.ref_box = store->LookupBox(options.ref);
    }
    if (!geo.ref_box) {
      std::move(done).Run(base::unexpected("unknown ref; take a new snapshot"));
      return base::ScopedClosureRunner();
    }
  }
  if (options.marks) {
    geo.som_items = PageDeltaCache::LatestVisibleInteractiveOf(contents);
  }
  std::move(done).Run(std::move(geo));
  return base::ScopedClosureRunner();
}

}

namespace {

void FillBitmap(SkBitmap& bm, int w, int h, uint32_t color) {
  bm.allocN32Pixels(w, h);
  for (uint32_t& px : bm.pixels) px = color;
}

void TestArgsAndValidation() {
  CHECK(ardia::ValidScreenshotRef("e1"));
  CHECK(ardia::ValidScreenshotRef("@e42"));
  CHECK(!ardia::ValidScreenshotRef(""));
  CHECK(!ardia::ValidScreenshotRef("e0"));
  CHECK(!ardia::ValidScreenshotRef("bad"));
  CHECK(ardia::ValidScreenshotHash("0123456789abcdef0123456789abcdef"));
  CHECK(!ardia::ValidScreenshotHash("zzzz"));
  CHECK(!ardia::ValidScreenshotHash(""));

  std::string err;
  auto ok_args = ardia::ScreenshotOptionsFromArgs(
      base::DictValue()
          .Set("ref", "@e3")
          .Set("marks", true)
          .Set("ifHashMatches", "0123456789abcdef0123456789abcdef"),
      &err);
  CHECK(ok_args.has_value());
  CHECK(ok_args->ref == "e3");
  CHECK(ok_args->marks);
  CHECK(ok_args->if_hash_matches == "0123456789abcdef0123456789abcdef");

  err.clear();
  auto conflict = ardia::ScreenshotOptionsFromArgs(
      base::DictValue()
          .Set("ref", "e1")
          .Set("clip", base::DictValue()
                           .Set("x", 0)
                           .Set("y", 0)
                           .Set("width", 100)
                           .Set("height", 100)),
      &err);
  CHECK(!conflict.has_value());
  CHECK(!err.empty());

  auto bad_hash = ardia::ScreenshotOptionsFromCdp(
      base::DictValue().Set("ifHashMatches", "not-hex!"));
  CHECK(!bad_hash.has_value());

  CHECK(!ardia::ScreenshotOptionsFromCdp(base::DictValue().Set("ref", 123))
             .has_value());
  CHECK(!ardia::ScreenshotOptionsFromCdp(
             base::DictValue().Set("ifHashMatches", 42))
             .has_value());
  CHECK(!ardia::ScreenshotOptionsFromCdp(base::DictValue().Set("clip", "bad"))
             .has_value());
  CHECK(!ardia::ScreenshotOptionsFromCdp(base::DictValue().Set("clip", 123))
             .has_value());
  CHECK(!ardia::ScreenshotOptionsFromCdp(base::DictValue().Set("marks", "yes"))
             .has_value());
  CHECK(!ardia::ScreenshotOptionsFromCdp(base::DictValue().Set("format", 99))
             .has_value());
  err.clear();
  CHECK(!ardia::ScreenshotOptionsFromArgs(base::DictValue().Set("clip", 123),
                                          &err)
             .has_value());
  CHECK(!err.empty());
  err.clear();
  CHECK(!ardia::ScreenshotOptionsFromArgs(base::DictValue().Set("format", 99),
                                          &err)
             .has_value());
  CHECK(!err.empty());
}

void TestHashDeterminismAndStrideIndependence() {
  SkBitmap a;
  FillBitmap(a, 16, 12, 0xFF112233u);
  const std::string h1 = ardia::ComputeBitmapHash(a);
  CHECK(h1.size() == 32);
  CHECK(ardia::ValidScreenshotHash(h1));
  CHECK(ardia::ComputeBitmapHash(a) == h1);

  SkBitmap padded;
  padded.w = 16;
  padded.h = 12;
  padded.stride_bytes = 24 * 4;
  padded.pixels.assign(24 * 12, 0xDEADBEEFu);
  for (int y = 0; y < 12; ++y) {
    for (int x = 0; x < 16; ++x) {
      padded.pixels[static_cast<size_t>(y) * 24 + x] = 0xFF112233u;
    }
  }
  CHECK(ardia::ComputeBitmapHash(padded) == h1);

  a.pixels[5] = 0xFF445566u;
  CHECK(ardia::ComputeBitmapHash(a) != h1);
}

void TestSomOverlayCropAndIfHashMatches() {
  content::RenderFrameHost main_rfh;
  main_rfh.token = "F1";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.view.view_bounds = gfx::Rect(0, 0, 800, 600);
  wc.view.dsf = 2.0;

  ardia::RefStore::CreateForWebContents(&wc);
  ardia::PageDeltaCache::CreateForWebContents(&wc);
  auto* refs = ardia::RefStore::FromWebContents(&wc);

  ardia::PageModel model;
  model.viewport = gfx::SizeF(800.0f, 600.0f);
  ardia::AxFrame f0;
  f0.token = "F1";
  f0.parent = -1;
  f0.reachable = true;
  model.frames.push_back(f0);
  ardia::AxItem btn;
  btn.dom = 101;
  btn.frame = 0;
  btn.role = "button";
  btn.name = "Submit";
  btn.box = gfx::RectF(100.0f, 50.0f, 160.0f, 40.0f);
  btn.visible = btn.box;
  btn.interactive = true;
  model.items.push_back(btn);
  model.by_dom[{0, 101}] = 0;

  const std::string ref = refs->RefFor(model, 0);
  CHECK(ref == "e1");
  ardia::PageSnapshotRecord rec;
  rec.url = "https://som.example/";
  rec.title = "SoM";
  rec.frame_id = "F1";
  rec.main_nav_seq = 1;
  rec.viewport = gfx::SizeF(800.0f, 600.0f);
  ardia::PageSnapshotItem snap_item;
  snap_item.ref = "e1";
  snap_item.role = "button";
  snap_item.name = "Submit";
  snap_item.box = btn.box;
  snap_item.visible = gfx::RectF(100.0f, 50.0f, 80.0f, 40.0f);
  snap_item.interactive = true;
  snap_item.frame = 0;
  snap_item.frame_token = "F1";
  rec.items.push_back(std::move(snap_item));
  ardia::PageDeltaCache::FromWebContents(&wc)->Record(rec);

  ardia::ScreenshotOptions crop_opts;
  crop_opts.ref = "e1";
  std::string err;
  auto src_rect = ardia::ResolveScreenshotSourceRect(
      &wc, crop_opts, gfx::Size(800, 600), 1.0, &err);
  CHECK(src_rect.has_value());
  CHECK(src_rect->x() == 100 && src_rect->y() == 50);
  CHECK(src_rect->width() == 160 && src_rect->height() == 40);

  err.clear();
  auto stale_rect = ardia::ResolveScreenshotSourceRect(
      &wc, crop_opts, gfx::Size(640, 480), 1.0, &err);
  CHECK(!stale_rect.has_value());
  CHECK(!err.empty());

  bool marks_stale = false;
  auto marks = ardia::CollectTabSomMarks(&wc, gfx::Rect(0, 0, 800, 600),
                                         gfx::Size(800, 600), 1.0,
                                         gfx::Size(1600, 1200), &marks_stale);
  CHECK(!marks_stale);
  CHECK(marks.size() == 1);
  CHECK(marks[0].ref == "e1");
  CHECK(marks[0].box.x() == 200.0f && marks[0].box.y() == 100.0f);
  CHECK(marks[0].box.width() == 160.0f && marks[0].box.height() == 80.0f);

  bool resized_stale = false;
  auto empty_stale = ardia::CollectTabSomMarks(&wc, gfx::Rect(0, 0, 640, 480),
                                               gfx::Size(640, 480), 1.0,
                                               gfx::Size(1280, 960), &resized_stale);
  CHECK(resized_stale);
  CHECK(empty_stale.empty());

  CHECK(ardia::CopyErrorText(content::CopyFromSurfaceError::kTimeout) == "timeout");
  CHECK(ardia::CopyErrorText(content::CopyFromSurfaceError::kFrameGone) == "frame-gone");

  SkBitmap base_bm;
  FillBitmap(base_bm, 400, 300, 0xFFFFFFFFu);
  const std::string clean_hash = ardia::ComputeBitmapHash(base_bm);
  std::vector<ardia::SomMark> local_marks = {
      {.ref = "e123456789", .label = "123456789", .box = gfx::RectF(20.0f, 20.0f, 100.0f, 40.0f)}};
  auto marked_res = ardia::ApplySomOverlay(base_bm, local_marks);
  CHECK(marked_res.has_value());
  SkBitmap marked = std::move(*marked_res);
  CHECK(ardia::ComputeBitmapHash(base_bm) == clean_hash);
  CHECK(ardia::ComputeBitmapHash(marked) != clean_hash);
  CHECK(marked.getColor(20, 20) != 0xFFFFFFFFu);

  auto first_pass = ardia::ProcessScreenshotBitmap(
      base_bm, ardia::ScreenshotFormat::kPng, 90, 1024 * 1024, true, local_marks,
      "");
  CHECK(first_pass.has_value());
  CHECK(!first_pass->unchanged);
  CHECK(!first_pass->data.empty());
  const std::string marked_hash = first_pass->bitmap_hash;
  CHECK(ardia::ValidScreenshotHash(marked_hash));

  const int encodes_before = gfx::PNGCodec::encode_calls;
  auto hit = ardia::ProcessScreenshotBitmap(
      base_bm, ardia::ScreenshotFormat::kPng, 90, 1024 * 1024, true, local_marks,
      marked_hash);
  CHECK(hit.has_value());
  CHECK(hit->unchanged);
  CHECK(hit->data.empty());
  CHECK(hit->bitmap_hash == marked_hash);
  CHECK(gfx::PNGCodec::encode_calls == encodes_before);

  ardia::ScreenshotOptions reply_opts;
  reply_opts.marks = true;
  base::DictValue reply = ardia::BuildScreenshotReply(
      *hit, reply_opts, local_marks, 400, 300,
      false, true);
  CHECK(reply.FindBool("unchanged").value_or(false));
  CHECK(*reply.FindString("bitmapHash") == marked_hash);
  CHECK(*reply.FindString("hash") == marked_hash);
  CHECK(reply.FindInt("width").value_or(0) == 400);
  CHECK(reply.FindInt("height").value_or(0) == 300);
  const auto* boxes = reply.FindList("boxes");
  CHECK(boxes && boxes->size() == 1);
  CHECK(*(*boxes)[0].GetDict().FindString("ref") == "e123456789");
}

void TestLiveGeometryRefreshAndClassicScrollbars() {
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-LIVE";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.view.view_bounds = gfx::Rect(0, 0, 1280, 720);
  wc.view.dsf = 1.0;
  wc.visibility = content::Visibility::VISIBLE;
  ardia::RefStore::CreateForWebContents(&wc);
  ardia::PageDeltaCache::CreateForWebContents(&wc);

  ardia::PageSnapshotRecord scrollbar_rec;
  scrollbar_rec.main_nav_seq = ardia::RefStore::MainNavSeqOf(&wc);
  scrollbar_rec.viewport = gfx::SizeF(1265.0f, 705.0f);
  ardia::PageSnapshotItem item;
  item.ref = "e1";
  item.interactive = true;
  item.box = gfx::RectF(10, 20, 80, 30);
  item.visible = item.box;
  scrollbar_rec.items.push_back(item);
  scrollbar_rec.by_ref["e1"] = 0;
  ardia::PageDeltaCache::FromWebContents(&wc)->Record(scrollbar_rec);

  bool stale = false;
  auto scrollbar_marks = ardia::CollectTabSomMarks(
      &wc, gfx::Rect(0, 0, 1280, 720), gfx::Size(1280, 720), 1.0,
      gfx::Size(1280, 720), &stale);
  CHECK(!stale);
  CHECK(scrollbar_marks.size() == 1);

  stale = false;
  auto resized_marks = ardia::CollectTabSomMarks(
      &wc, gfx::Rect(0, 0, 800, 600), gfx::Size(800, 600), 1.0,
      gfx::Size(800, 600), &stale);
  CHECK(stale);
  CHECK(resized_marks.empty());

  gfx::RectF live_box(10, 150, 80, 30);
  bool live_present = true;
  int refresh_calls = 0;
  ardia::g_refresh_geometry =
      [&](content::WebContents* contents,
          const ardia::ScreenshotOptions& opts)
      -> base::expected<ardia::RefreshedScreenshotGeometry, std::string> {
    ++refresh_calls;
    if (!opts.ref.empty() && !live_present) {
      return base::unexpected("unknown or stale ref; take a new snapshot");
    }
    ardia::RefreshedScreenshotGeometry geo;
    geo.main_nav_seq = ardia::RefStore::MainNavSeqOf(contents);
    geo.viewport = gfx::SizeF(1265.0f, 705.0f);
    if (!opts.ref.empty()) {
      geo.ref_box = live_box;
    }
    if (opts.marks) {
      ardia::PageSnapshotItem moved;
      moved.ref = "e1";
      moved.interactive = true;
      moved.box = live_box;
      moved.visible = live_box;
      geo.som_items.push_back(moved);
    }
    return geo;
  };

  auto run_capture = [&](ardia::ScreenshotOptions opts) {
    base::expected<base::DictValue, std::string> outcome =
        base::unexpected(std::string("unset"));
    ardia::CaptureTabScreenshot(
        &wc, std::move(opts),
        base::BindOnce(
            [](base::expected<base::DictValue, std::string>* out,
               base::expected<base::DictValue, std::string> res) {
              *out = std::move(res);
            },
            &outcome));
    CHECK(refresh_calls == 0);
    while (!main_rfh.visual_callbacks.empty()) {
      auto cb = std::move(main_rfh.visual_callbacks.back());
      main_rfh.visual_callbacks.pop_back();
      std::move(cb).Run(true);
    }
    base::SequencedTaskRunner::GetCurrentDefault()->Drain();
    return outcome;
  };

  wc.view.copy_requests.clear();
  refresh_calls = 0;
  ardia::ScreenshotOptions ref_opts;
  ref_opts.ref = "e1";
  ref_opts.format = ardia::ScreenshotFormat::kPng;
  auto ref_res = run_capture(std::move(ref_opts));
  CHECK(refresh_calls == 1);
  CHECK(ref_res.has_value());
  CHECK(!wc.view.copy_requests.empty());
  CHECK(wc.view.copy_requests.back().first.y() == 150);

  refresh_calls = 0;
  ardia::ScreenshotOptions marks_opts;
  marks_opts.marks = true;
  marks_opts.format = ardia::ScreenshotFormat::kPng;
  auto marks_res = run_capture(std::move(marks_opts));
  CHECK(refresh_calls == 1);
  CHECK(marks_res.has_value());
  const auto* live_boxes = marks_res->FindList("boxes");
  CHECK(live_boxes && live_boxes->size() == 1);
  CHECK((*live_boxes)[0].GetDict().FindDouble("y").value_or(0.0) == 150.0);

  refresh_calls = 0;
  live_present = true;
  live_box = gfx::RectF(10, 150, 80, 30);
  wc.view.copy_requests.clear();
  int copy_attempt = 0;
  wc.view.copy_handler = [&](const gfx::Rect&, const gfx::Size& output)
      -> content::CopyFromSurfaceResult {
    ++copy_attempt;
    if (copy_attempt == 1) {
      live_box = gfx::RectF(400, 150, 80, 30);
      return base::unexpected(content::CopyFromSurfaceError::kVizSentEmptyBitmap);
    }
    content::CopyFromSurfaceSuccess ok;
    ok.bitmap.allocN32Pixels(output.width(), output.height());
    return ok;
  };
  base::expected<base::DictValue, std::string> retry_res =
      base::unexpected(std::string("unset"));
  ardia::ScreenshotOptions retry_opts;
  retry_opts.ref = "e1";
  retry_opts.marks = true;
  retry_opts.format = ardia::ScreenshotFormat::kPng;
  ardia::CaptureTabScreenshot(
      &wc, std::move(retry_opts),
      base::BindOnce(
          [](base::expected<base::DictValue, std::string>* out,
             base::expected<base::DictValue, std::string> res) {
            *out = std::move(res);
          },
          &retry_res));
  while (!main_rfh.visual_callbacks.empty() || !retry_res.has_value()) {
    while (!main_rfh.visual_callbacks.empty()) {
      auto cb = std::move(main_rfh.visual_callbacks.back());
      main_rfh.visual_callbacks.pop_back();
      std::move(cb).Run(true);
    }
    base::SequencedTaskRunner::GetCurrentDefault()->Drain();
    if (main_rfh.visual_callbacks.empty()) {
      break;
    }
  }
  CHECK(retry_res.has_value());
  CHECK(refresh_calls == 2);
  CHECK(wc.view.copy_requests.size() == 2);
  CHECK(wc.view.copy_requests[0].first.x() == 10);
  CHECK(wc.view.copy_requests[1].first.x() == 400);
  const auto* retry_boxes = retry_res->FindList("boxes");
  CHECK(retry_boxes && retry_boxes->size() == 1);
  CHECK((*retry_boxes)[0].GetDict().FindDouble("x").value_or(-1.0) == 0.0);
  wc.view.copy_handler = nullptr;

  refresh_calls = 0;
  live_present = true;
  live_box = gfx::RectF(10, 150, 80, 30);
  content::RenderFrameHost ad_frame;
  ad_frame.primary_main = false;
  ad_frame.token = "AD-IFRAME";
  int churn_budget = 1;
  ardia::g_refresh_geometry =
      [&](content::WebContents* contents,
          const ardia::ScreenshotOptions& opts)
      -> base::expected<ardia::RefreshedScreenshotGeometry, std::string> {
    ++refresh_calls;
    if (churn_budget > 0) {
      --churn_budget;
      contents->NotifyRenderFrameCreated(&ad_frame);
      contents->NotifyRenderFrameDeleted(&ad_frame);
    }
    ardia::RefreshedScreenshotGeometry geo;
    geo.main_nav_seq = ardia::RefStore::MainNavSeqOf(contents);
    geo.viewport = gfx::SizeF(1265.0f, 705.0f);
    if (!opts.ref.empty()) geo.ref_box = live_box;
    if (opts.marks) {
      ardia::PageSnapshotItem moved;
      moved.ref = "e1";
      moved.interactive = true;
      moved.box = live_box;
      moved.visible = live_box;
      geo.som_items.push_back(moved);
    }
    return geo;
  };
  ardia::ScreenshotOptions churn_once_opts;
  churn_once_opts.marks = true;
  churn_once_opts.format = ardia::ScreenshotFormat::kPng;
  auto churn_once_res = run_capture(std::move(churn_once_opts));
  CHECK(churn_once_res.has_value());
  CHECK(refresh_calls == 2);

  refresh_calls = 0;
  churn_budget = 3;
  ardia::ScreenshotOptions churn_twice_opts;
  churn_twice_opts.marks = true;
  churn_twice_opts.format = ardia::ScreenshotFormat::kPng;
  auto churn_twice_res = run_capture(std::move(churn_twice_opts));
  CHECK(!churn_twice_res.has_value());
  CHECK(refresh_calls == 2);

  refresh_calls = 0;
  live_present = false;
  ardia::g_refresh_geometry =
      [&](content::WebContents*, const ardia::ScreenshotOptions&)
      -> base::expected<ardia::RefreshedScreenshotGeometry, std::string> {
    ++refresh_calls;
    return base::unexpected("unknown or stale ref; take a new snapshot");
  };
  ardia::ScreenshotOptions gone_opts;
  gone_opts.ref = "e1";
  auto gone_res = run_capture(std::move(gone_opts));
  CHECK(refresh_calls == 1);
  CHECK(!gone_res.has_value());
  ardia::g_refresh_geometry = nullptr;
}

}

int main() {
  TestArgsAndValidation();
  TestHashDeterminismAndStrideIndependence();
  TestSomOverlayCropAndIfHashMatches();
  TestLiveGeometryRefreshAndClassicScrollbars();
  std::puts("track b screenshot som scenarios passed");
  return 0;
}
