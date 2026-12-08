#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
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
#include "base/task/thread_pool.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_screenshot.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "ui/gfx/codec/webp_codec.h"

namespace {

using CopyDone =
    base::OnceCallback<void(const content::CopyFromSurfaceResult&)>;
using ShotResult = base::expected<base::DictValue, std::string>;

constexpr base::TimeDelta kCopyWatchdog = base::Seconds(6);

void Drain() {
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
}

void Record(std::vector<ShotResult>* out, ShotResult result) {
  out->push_back(std::move(result));
}

void CommitFrames(content::RenderFrameHost& frame) {
  auto callbacks = std::move(frame.visual_callbacks);
  frame.visual_callbacks.clear();
  for (auto& callback : callbacks) {
    std::move(callback).Run(true);
  }
  Drain();
}

void Copy(CopyDone done, int width, int height) {
  content::CopyFromSurfaceSuccess ok;
  ok.bitmap = {width, height};
  std::move(done).Run(ok);
  Drain();
}

void ExpectIdle() {
  CHECK(ardia::ScreenshotSlotsInUseForTesting() == 0);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() == 0);
}

}

void TestConcurrentMaxSizeScreenshotsShareOneBudget() {
  CHECK(ardia::ScreenshotReservationBytes(gfx::Size(8000, 5000)) ==
        ardia::kScreenshotBytesInFlight);
  const gfx::Size largest =
      ardia::ComputeScreenshotOutputSize(gfx::Size(8000, 5000), 1.0f, 0);
  CHECK(largest.width() == 8000 && largest.height() == 5000);
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN_BUDGET";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.view.dsf = 1.0;
  wc.view.view_bounds = gfx::Rect(0, 0, 8000, 5000);
  wc.visibility = content::Visibility::VISIBLE;
  std::vector<CopyDone> copies;
  wc.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size& output,
                                   CopyDone done) {
    CHECK(output.width() == 8000 && output.height() == 5000);
    copies.push_back(std::move(done));
  };
  std::vector<int64_t> reserved_while_encoding;
  gfx::WebpCodec::ResetCalls();
  gfx::WebpCodec::override_encode =
      [&](const SkBitmap&, int, int method) -> std::optional<std::vector<uint8_t>> {
    reserved_while_encoding.push_back(ardia::ScreenshotBytesInFlightForTesting());
    return std::vector<uint8_t>(method == 2 ? 90 : 60, 0x42);
  };
  base::ThreadPool::defer() = true;

  std::vector<ShotResult> results;
  for (int i = 0; i < 3; ++i) {
    ardia::ScreenshotOptions opts;
    opts.format = ardia::ScreenshotFormat::kWebp;
    opts.quality = 75;
    opts.max_encoded_bytes = 100;
    ardia::CaptureTabScreenshot(&wc, opts, base::BindOnce(&Record, &results));
  }
  CHECK(main_rfh.visual_callbacks.size() == 3);
  CommitFrames(main_rfh);
  CHECK(copies.size() == 1);
  CHECK(wc.view.copy_requests.size() == 1);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
        ardia::kScreenshotBytesInFlight);

  for (size_t round = 0; round < 3; ++round) {
    CHECK(copies.size() == 1);
    CopyDone done = std::move(copies[0]);
    copies.clear();
    Copy(std::move(done), 8000, 5000);
    CHECK(copies.empty());
    CHECK(base::ThreadPool::pending().size() == 1);
    CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
          ardia::kScreenshotBytesInFlight);
    base::ThreadPool::RunPending();
    Drain();
    CHECK(results.size() == round + 1);
    CHECK(results.back().has_value());
  }
  CHECK(wc.view.copy_requests.size() == 3);
  CHECK(reserved_while_encoding.size() == 6);
  for (int64_t reserved : reserved_while_encoding) {
    CHECK(reserved == ardia::kScreenshotBytesInFlight);
  }
  ExpectIdle();

  base::ThreadPool::defer() = false;
  gfx::WebpCodec::ResetCalls();
  wc.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}

void TestSmallScreenshotsRunBesideEachOtherWithinTheBudget() {
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN_BUDGET_SMALL";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.view.dsf = 2.0;
  wc.view.view_bounds = gfx::Rect(0, 0, 1600, 1000);
  wc.visibility = content::Visibility::VISIBLE;
  std::vector<CopyDone> copies;
  wc.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size&,
                                   CopyDone done) {
    copies.push_back(std::move(done));
  };
  std::vector<ShotResult> results;
  for (int i = 0; i < 4; ++i) {
    ardia::CaptureTabScreenshot(&wc, ardia::ScreenshotOptions(),
                                base::BindOnce(&Record, &results));
  }
  CommitFrames(main_rfh);
  CHECK(copies.size() == 4);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
        4 * ardia::ScreenshotReservationBytes(gfx::Size(3200, 2000)));
  for (auto& done : copies) {
    Copy(std::move(done), 3200, 2000);
  }
  CHECK(results.size() == 4);
  for (const ShotResult& result : results) {
    CHECK(result.has_value());
  }
  ExpectIdle();
  wc.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}

void TestDroppedCopyCallbackCannotStrandASlot() {
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN_WATCHDOG";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.view.dsf = 1.0;
  wc.view.view_bounds = gfx::Rect(0, 0, 800, 600);
  wc.visibility = content::Visibility::VISIBLE;
  const int64_t one_copy =
      ardia::ScreenshotReservationBytes(gfx::Size(800, 600));

  {
    std::vector<CopyDone> stranded;
    wc.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size&,
                                     CopyDone done) {
      stranded.push_back(std::move(done));
    };
    std::vector<ShotResult> results;
    ardia::ScreenshotOptions opts;
    opts.owner = "drops-its-copy";
    ardia::CaptureTabScreenshot(&wc, opts, base::BindOnce(&Record, &results));
    CommitFrames(main_rfh);
    CHECK(stranded.size() == 1);
    ardia::CancelCliOps("drops-its-copy");
    Drain();
    CHECK(results.size() == 1);
    CHECK(!results[0].has_value());
    CHECK(ardia::ScreenshotSlotsInUseForTesting() == 0);
    CHECK(ardia::ScreenshotBytesInFlightForTesting() == one_copy);
    base::OneShotTimer::AdvanceAndRun(base::Seconds(24));
    Drain();
    CHECK(ardia::ScreenshotBytesInFlightForTesting() == one_copy);
    Copy(std::move(stranded[0]), 800, 600);
    CHECK(results.size() == 1);
    ExpectIdle();
  }

  {
    std::vector<CopyDone> stranded;
    wc.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size& output,
                                     CopyDone done) {
      if (stranded.size() < 4) {
        stranded.push_back(std::move(done));
        return;
      }
      content::CopyFromSurfaceSuccess ok;
      ok.bitmap = {output.width(), output.height()};
      std::move(done).Run(ok);
    };
    std::vector<ShotResult> results;
    for (int i = 0; i < 5; ++i) {
      ardia::CaptureTabScreenshot(&wc, ardia::ScreenshotOptions(),
                                  base::BindOnce(&Record, &results));
    }
    CHECK(main_rfh.visual_callbacks.size() == 4);
    CommitFrames(main_rfh);
    CHECK(stranded.size() == 4);
    CHECK(ardia::ScreenshotSlotsInUseForTesting() == 4);
    CHECK(results.empty());
    base::OneShotTimer::AdvanceAndRun(kCopyWatchdog);
    Drain();
    CHECK(ardia::ScreenshotBytesInFlightForTesting() == 4 * one_copy);
    CHECK(main_rfh.visual_callbacks.size() == 4);
    CommitFrames(main_rfh);
    CHECK(results.size() == 4);
    CHECK(main_rfh.visual_callbacks.size() == 1);
    CommitFrames(main_rfh);
    CHECK(results.size() == 5);
    for (const ShotResult& result : results) {
      CHECK(result.has_value());
    }
    CHECK(ardia::ScreenshotSlotsInUseForTesting() == 0);
    CHECK(ardia::ScreenshotBytesInFlightForTesting() == 4 * one_copy);
    Copy(std::move(stranded[0]), 800, 600);
    stranded.erase(stranded.begin());
    CHECK(ardia::ScreenshotBytesInFlightForTesting() == 3 * one_copy);
    stranded.clear();
    Drain();
    CHECK(results.size() == 5);
    ExpectIdle();
  }
  wc.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}

void TestAResizedRetryNeverWaitsBehindTheBytesItHeld() {
  content::RenderFrameHost a_rfh;
  a_rfh.token = "MAIN_RESIZED_A";
  content::WebContents a;
  a.main_frame = &a_rfh;
  a.view.dsf = 1.0;
  a.view.view_bounds = gfx::Rect(0, 0, 7500, 4800);
  a.visibility = content::Visibility::VISIBLE;
  content::RenderFrameHost b_rfh;
  b_rfh.token = "MAIN_RESIZED_B";
  content::WebContents b;
  b.main_frame = &b_rfh;
  b.view.dsf = 1.0;
  b.view.view_bounds = gfx::Rect(0, 0, 8000, 5000);
  b.visibility = content::Visibility::VISIBLE;
  std::vector<CopyDone> a_copies;
  std::vector<CopyDone> b_copies;
  std::vector<gfx::Size> a_requested;
  a.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size& output,
                                  CopyDone done) {
    a_requested.push_back(output);
    a_copies.push_back(std::move(done));
  };
  b.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size&,
                                  CopyDone done) {
    b_copies.push_back(std::move(done));
  };

  std::vector<ShotResult> a_results;
  std::vector<ShotResult> b_results;
  ardia::CaptureTabScreenshot(&a, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &a_results));
  CommitFrames(a_rfh);
  CHECK(a_copies.size() == 1);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
        ardia::ScreenshotReservationBytes(gfx::Size(7500, 4800)));
  ardia::CaptureTabScreenshot(&b, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &b_results));
  CommitFrames(b_rfh);
  CHECK(b_copies.empty());

  CopyDone failed = std::move(a_copies[0]);
  a_copies.clear();
  std::move(failed).Run(base::unexpected(
      content::CopyFromSurfaceError::kVizSentEmptyBitmap));
  Drain();
  CHECK(b_copies.size() == 1);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
        ardia::kScreenshotBytesInFlight);

  a.view.view_bounds = gfx::Rect(0, 0, 8000, 5000);
  CommitFrames(a_rfh);
  CHECK(a_copies.empty());
  Copy(std::move(b_copies[0]), 8000, 5000);
  b_copies.clear();
  CHECK(b_results.size() == 1 && b_results[0].has_value());
  CHECK(a_copies.size() == 1);
  CHECK(a_requested.size() == 2);
  CHECK(a_requested[0].width() == 7500 && a_requested[0].height() == 4800);
  CHECK(a_requested[1].width() == 8000 && a_requested[1].height() == 5000);
  Copy(std::move(a_copies[0]), 8000, 5000);
  a_copies.clear();
  CHECK(a_results.size() == 1 && a_results[0].has_value());
  ExpectIdle();
  a.view.async_copy_handler = nullptr;
  b.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}

void TestAQueuedReuseThatWasResizedAsksForAFreshFrame() {
  content::RenderFrameHost a_rfh;
  a_rfh.token = "MAIN_HOLDS_BUDGET";
  content::WebContents a;
  a.main_frame = &a_rfh;
  a.view.dsf = 1.0;
  a.view.view_bounds = gfx::Rect(0, 0, 8000, 5000);
  a.visibility = content::Visibility::VISIBLE;
  std::vector<CopyDone> a_copies;
  a.view.async_copy_handler = [&](const gfx::Rect&, const gfx::Size&,
                                  CopyDone done) {
    a_copies.push_back(std::move(done));
  };
  content::RenderFrameHost b_rfh;
  b_rfh.token = "MAIN_QUEUED_REUSE";
  content::WebContents b;
  b.main_frame = &b_rfh;
  b.view.dsf = 1.0;
  b.view.view_bounds = gfx::Rect(0, 0, 800, 600);
  b.visibility = content::Visibility::VISIBLE;
  ardia::ScreenshotOptions reuse;
  reuse.fresh_frame = false;

  std::vector<ShotResult> b_results;
  ardia::CaptureTabScreenshot(&b, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &b_results));
  CommitFrames(b_rfh);
  CHECK(b_results.size() == 1 && b_results[0].has_value());
  ardia::CaptureTabScreenshot(&b, reuse, base::BindOnce(&Record, &b_results));
  Drain();
  CHECK(b_rfh.visual_callbacks.empty());
  CHECK(b_results.size() == 2 && b_results[1].has_value());
  CHECK(b.view.copy_requests.size() == 2);

  std::vector<ShotResult> a_results;
  ardia::CaptureTabScreenshot(&a, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &a_results));
  CommitFrames(a_rfh);
  CHECK(a_copies.size() == 1);
  CHECK(ardia::ScreenshotBytesInFlightForTesting() ==
        ardia::kScreenshotBytesInFlight);

  ardia::CaptureTabScreenshot(&b, reuse, base::BindOnce(&Record, &b_results));
  Drain();
  CHECK(b_rfh.visual_callbacks.empty());
  CHECK(b.view.copy_requests.size() == 2);
  b.view.view_bounds = gfx::Rect(0, 0, 1000, 700);

  Copy(std::move(a_copies[0]), 8000, 5000);
  a_copies.clear();
  CHECK(a_results.size() == 1 && a_results[0].has_value());
  CHECK(b.view.copy_requests.size() == 2);
  CHECK(b_rfh.visual_callbacks.size() == 1);
  CommitFrames(b_rfh);
  CHECK(b.view.copy_requests.size() == 3);
  CHECK(b.view.copy_requests.back().second.width() == 1000);
  CHECK(b_results.size() == 3 && b_results[2].has_value());
  CHECK(b_results[2]->FindInt("width") == 1000);
  CHECK(b_results[2]->FindBool("freshFrame") == true);
  ExpectIdle();
  a.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}

void TestADeadWaiterAtTheHeadNeverStallsTheQueue() {
  auto tab = [](content::RenderFrameHost& rfh, content::WebContents& wc,
                const char* token, int width, int height,
                std::vector<CopyDone>* copies) {
    rfh.token = token;
    wc.main_frame = &rfh;
    wc.view.dsf = 1.0;
    wc.view.view_bounds = gfx::Rect(0, 0, width, height);
    wc.visibility = content::Visibility::VISIBLE;
    wc.view.async_copy_handler = [copies](const gfx::Rect&, const gfx::Size&,
                                          CopyDone done) {
      copies->push_back(std::move(done));
    };
  };
  content::RenderFrameHost b_rfh, a_rfh, c_rfh;
  content::WebContents b, a, c;
  std::vector<CopyDone> b_copies, a_copies, c_copies;
  tab(b_rfh, b, "MAIN_STALLED_HOLDER", 5000, 4000, &b_copies);
  tab(a_rfh, a, "MAIN_DEAD_HEAD", 8000, 5000, &a_copies);
  tab(c_rfh, c, "MAIN_BEHIND_HEAD", 4000, 2500, &c_copies);
  std::vector<ShotResult> b_results, a_results, c_results;

  ardia::CaptureTabScreenshot(&b, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &b_results));
  CommitFrames(b_rfh);
  CHECK(b_copies.size() == 1);
  ardia::ScreenshotOptions head;
  head.owner = "dead-head";
  ardia::CaptureTabScreenshot(&a, head, base::BindOnce(&Record, &a_results));
  CommitFrames(a_rfh);
  ardia::CaptureTabScreenshot(&c, ardia::ScreenshotOptions(),
                              base::BindOnce(&Record, &c_results));
  CommitFrames(c_rfh);
  CHECK(a_copies.empty());
  CHECK(c_copies.empty());

  ardia::CancelCliOps("dead-head");
  Drain();
  CHECK(a_results.size() == 1 && !a_results[0].has_value());
  CHECK(c_copies.size() == 1);
  Copy(std::move(c_copies[0]), 4000, 2500);
  c_copies.clear();
  CHECK(c_results.size() == 1 && c_results[0].has_value());
  Copy(std::move(b_copies[0]), 5000, 4000);
  b_copies.clear();
  CHECK(b_results.size() == 1 && b_results[0].has_value());
  ExpectIdle();
  b.view.async_copy_handler = nullptr;
  a.view.async_copy_handler = nullptr;
  c.view.async_copy_handler = nullptr;
  base::OneShotTimer::ClearAll();
}
