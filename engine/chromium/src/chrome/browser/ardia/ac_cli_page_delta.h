// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_PAGE_DELTA_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_PAGE_DELTA_H_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/weak_ptr.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size_f.h"

class GURL;

namespace content {
class NavigationHandle;
class Page;
class RenderFrameHost;
class WebContents;
}

namespace ardia {

class CliPolicyWatch;
struct SnapshotRender;

inline constexpr size_t kMaxPageDeltaHistory = 8;
inline constexpr size_t kMaxPageDeltaBytes = 256 * 1024;
inline constexpr size_t kMaxPageDeltaEntries = 600;

struct PageSnapshotItem {
  std::string ref;
  std::string fp;
  std::string role;
  std::string name;
  std::string value;
  gfx::RectF box;
  gfx::RectF visible;
  int depth = 0;
  int frame = 0;
  std::string frame_token;
  int dom = 0;
  bool disabled = false;
  bool focused = false;
  int checked = -1;
  int expanded = -1;
  bool offscreen = false;
  bool redacted = false;
  bool interactive = false;
  std::string occluded_by;
  bool blocker = false;
};

struct PageSnapshotRecord {
  uint64_t snapshot_gen = 0;
  uint64_t main_nav_seq = 1;
  int ref_generation = 1;
  std::string frame_id;
  std::string url;
  std::string title;
  std::string scope = "page";
  std::string modal_ref;
  std::string modal_name;
  std::string focused_ref;
  gfx::SizeF viewport;
  bool interactive_only = false;
  bool whole_page = false;
  bool occlusion = true;
  size_t max_refs = 0;
  size_t max_text = 0;
  bool truncated = false;
  std::vector<PageSnapshotItem> items;
  std::map<std::string, size_t> by_ref;
};

std::string SafePageUrl(const GURL& url);

base::DictValue BoundsValue(const gfx::RectF& box);

base::DictValue SerializeSnapshotItem(const PageSnapshotItem& item);

base::DictValue FullRequiredPageDelta(const PageSnapshotRecord& current,
                                      std::optional<uint64_t> since_gen,
                                      const char* reason);

void FitFullRequiredToBudget(base::DictValue* delta, size_t max_bytes);

PageSnapshotRecord CaptureSnapshotRecord(
    const PageModel& model,
    RefStore* refs,
    const std::map<int, int>& occluded_by,
    const SnapshotRender& render,
    const std::string& url,
    const std::string& title);

class PageDeltaHistory {
 public:
  PageDeltaHistory();
  PageDeltaHistory(const PageDeltaHistory&) = delete;
  PageDeltaHistory& operator=(const PageDeltaHistory&) = delete;
  ~PageDeltaHistory();

  uint64_t Record(PageSnapshotRecord record);
  void UpdateLatestObserved(PageSnapshotRecord record);
  void Invalidate();

  uint64_t latest_gen() const { return latest_gen_; }
  uint64_t next_gen() const { return next_gen_; }
  size_t size() const { return history_.size(); }
  const PageSnapshotRecord* Find(uint64_t snapshot_gen) const;
  const PageSnapshotRecord* Latest() const;
  const PageSnapshotRecord* LatestGeometry() const;

  base::DictValue BuildDelta(std::optional<uint64_t> since_gen,
                             const PageSnapshotRecord& current,
                             size_t max_bytes = kMaxPageDeltaBytes) const;

 private:
  std::deque<PageSnapshotRecord> history_;
  std::optional<PageSnapshotRecord> latest_observed_;
  uint64_t next_gen_ = 1;
  uint64_t latest_gen_ = 0;
};

class PageDeltaCache : public content::WebContentsUserData<PageDeltaCache>,
                       public content::WebContentsObserver {
 public:
  ~PageDeltaCache() override;

  uint64_t Record(PageSnapshotRecord record);
  void UpdateLatestObserved(PageSnapshotRecord record);
  base::DictValue BuildDelta(std::optional<uint64_t> since_gen,
                             const PageSnapshotRecord& current,
                             size_t max_bytes = kMaxPageDeltaBytes) const;
  void Invalidate();

  uint64_t latest_gen() const { return history_.latest_gen(); }
  uint64_t next_gen() const { return history_.next_gen(); }
  const PageSnapshotRecord* latest() const { return history_.Latest(); }
  const PageSnapshotRecord* latest_geometry() const {
    return history_.LatestGeometry();
  }

  static uint64_t LatestGenOf(content::WebContents* contents);
  static std::vector<PageSnapshotItem> LatestVisibleInteractiveOf(
      content::WebContents* contents);

  void DidFinishNavigation(content::NavigationHandle* navigation) override;
  void PrimaryPageChanged(content::Page& page) override;
  void RenderFrameHostChanged(content::RenderFrameHost* old_host,
                              content::RenderFrameHost* new_host) override;

 private:
  friend class content::WebContentsUserData<PageDeltaCache>;
  explicit PageDeltaCache(content::WebContents* contents);

  PageDeltaHistory history_;
  std::unique_ptr<CliPolicyWatch> policy_;
  base::WeakPtrFactory<PageDeltaCache> weak_factory_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}

#endif
