// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_FRAMES_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_FRAMES_H_

#include <cstdint>
#include <memory>

#include "base/memory/weak_ptr.h"
#include "content/public/browser/web_contents_observer.h"
#include "ui/gfx/geometry/size.h"

namespace content {
class WebContents;
}

namespace ardia {

class CliPolicyWatch;

struct ScreenshotGeometry {
  gfx::Size view_size;
  double device_scale = 0;
  double zoom = 0;

  bool Matches(const ScreenshotGeometry& other) const {
    return view_size.width() == other.view_size.width() &&
           view_size.height() == other.view_size.height() &&
           device_scale == other.device_scale && zoom == other.zoom;
  }
};

bool HasCrossProcessFrame(content::WebContents* contents);

class ScreenshotFrameTracker : public content::WebContentsObserver {
 public:
  static ScreenshotFrameTracker& For(content::WebContents* contents);
  static ScreenshotFrameTracker* Find(content::WebContents* contents);

  explicit ScreenshotFrameTracker(content::WebContents* contents);
  ScreenshotFrameTracker(const ScreenshotFrameTracker&) = delete;
  ScreenshotFrameTracker& operator=(const ScreenshotFrameTracker&) = delete;
  ~ScreenshotFrameTracker() override;

  uint64_t generation() const { return generation_; }
  bool CanReuseCommittedFrame(const ScreenshotGeometry& now);
  void WatchPresentation();
  void MarkCopiedFreshFrame(uint64_t started_generation,
                            const ScreenshotGeometry& copied);
  void MarkDirty();
  void NoteGeometry(const ScreenshotGeometry& now);

  void DidStartNavigation(content::NavigationHandle*) override;
  void DidFinishNavigation(content::NavigationHandle*) override;
  void PrimaryPageChanged(content::Page&) override;
  void RenderFrameCreated(content::RenderFrameHost*) override;
  void RenderFrameDeleted(content::RenderFrameHost*) override;
  void RenderFrameHostChanged(content::RenderFrameHost*,
                              content::RenderFrameHost*) override;
  void OnVisibilityChanged(content::Visibility) override;
  void WebContentsDestroyed() override;

 private:
  void Presented(uint64_t requested_generation, bool presented);

  uint64_t generation_ = 1;
  uint64_t copied_generation_ = 0;
  uint64_t presented_generation_ = 0;
  uint64_t presentation_requested_generation_ = 0;
  ScreenshotGeometry copied_geometry_;
  ScreenshotGeometry noted_geometry_;
  std::unique_ptr<CliPolicyWatch> policy_;
  base::WeakPtrFactory<ScreenshotFrameTracker> weak_factory_{this};
};

}

#endif
