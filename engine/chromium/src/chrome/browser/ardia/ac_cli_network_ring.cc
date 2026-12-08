// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_network_ring.h"

#include <algorithm>
#include <deque>
#include <limits>
#include <optional>
#include <string>
#include <utility>

#include "base/no_destructor.h"
#include "base/scoped_observation.h"
#include "base/strings/string_util.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "chrome/browser/devtools/devtools_availability_checker.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_collection_observer.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "net/base/net_errors.h"
#include "services/network/public/cpp/request_destination.h"
#include "third_party/blink/public/mojom/loader/resource_load_info.mojom.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace ardia {
namespace {

constexpr size_t kMaxUrlBytes = 512;
constexpr size_t kMaxMethodBytes = 16;
constexpr size_t kMaxResourceTypeBytes = 32;
constexpr size_t kMaxNetErrorBytes = 64;

struct NetworkRingCounts {
  uint64_t captured = 0;
  uint64_t evicted = 0;
  uint64_t reads = 0;
  uint64_t rings = 0;
  uint64_t slow = 0;
  uint64_t failed = 0;
};

NetworkRingCounts& Counts() {
  static NetworkRingCounts counts;
  return counts;
}

int Clamped(uint64_t count) {
  return count > static_cast<uint64_t>(std::numeric_limits<int>::max())
             ? std::numeric_limits<int>::max()
             : static_cast<int>(count);
}

std::string ClipBytes(const std::string& text, size_t max_bytes) {
  std::string out;
  base::TruncateUTF8ToByteSize(text, max_bytes, &out);
  return out;
}

std::string StripAndClipUrl(const GURL& url) {
  GURL::Replacements strip;
  strip.ClearUsername();
  strip.ClearPassword();
  strip.ClearQuery();
  strip.ClearRef();
  return ClipBytes(url.ReplaceComponents(strip).spec(), kMaxUrlBytes);
}

GURL ClipPolicyUrl(const GURL& url) {
  if (!url.is_valid()) return GURL();
  if (url.SchemeIsHTTPOrHTTPS() || url.SchemeIsWSOrWSS() || url.SchemeIsFile())
    return GURL(StripAndClipUrl(url));
  return GURL(ClipBytes(url.spec(), kMaxUrlBytes));
}

uint64_t& LastGeneration() {
  static uint64_t generation = 0;
  return generation;
}

std::string ResourceTypeName(network::mojom::RequestDestination destination) {
  const std::string name = network::RequestDestinationToString(destination);
  return ClipBytes(name.empty() ? std::string("fetch") : name,
                   kMaxResourceTypeBytes);
}

struct NetworkEntry {
  uint64_t seq = 0;
  double time = 0;
  std::string method;
  std::string url;
  int status = 0;
  std::string net_error;
  std::string resource_type;
  int64_t duration_ms = 0;
  bool main_frame = false;
  bool failed = false;
  bool slow = false;
  bool withheld = false;
  bool plugin_restricted = false;
  GURL frame_url;
};

class NetworkRing : public content::WebContentsObserver,
                    public content::WebContentsUserData<NetworkRing> {
 public:
  ~NetworkRing() override = default;

  uint64_t last_seq() const { return last_seq_; }
  uint64_t generation() const { return generation_; }

  void ResourceLoadComplete(
      content::RenderFrameHost* render_frame_host,
      const content::GlobalRequestID& request_id,
      const GURL& original_url,
      const blink::mojom::ResourceLoadInfo& info) override {
    if (web_contents()->GetBrowserContext()->IsOffTheRecord()) {
      return;
    }
    int64_t duration_ms = 0;
    if (!info.load_timing_info.request_start.is_null()) {
      duration_ms = std::max<int64_t>(
          0, (base::TimeTicks::Now() - info.load_timing_info.request_start)
                 .InMilliseconds());
    }
    if (!ShouldRecordNetworkLoad(info.net_error, info.http_status_code,
                                 duration_ms)) {
      return;
    }
    NetworkEntry entry;
    entry.seq = ++last_seq_;
    entry.time = base::Time::Now().InMillisecondsFSinceUnixEpoch();
    entry.main_frame =
        render_frame_host && !render_frame_host->GetParentOrOuterDocument();
    entry.failed = info.net_error != net::OK || info.http_status_code >= 400;
    entry.slow = duration_ms >= kSlowNetworkRequestMs;
    entry.withheld = !render_frame_host || CliFrameRefused(render_frame_host);
    if (!entry.withheld) {
      const GURL& frame_url = render_frame_host->GetLastCommittedURL();
      const GURL& page_url = web_contents()->GetLastCommittedURL();
      entry.method = ClipBytes(info.method.empty() ? std::string("GET")
                                                   : info.method,
                               kMaxMethodBytes);
      const GURL& chosen =
          info.final_url.is_valid() ? info.final_url : original_url;
      entry.plugin_restricted =
          CliFramePluginRestricted(render_frame_host) ||
          page_url.SchemeIsFile() || CliPluginRefusedUrl(page_url) ||
          chosen.SchemeIsFile() || CliPluginRefusedUrl(chosen);
      entry.frame_url = ClipPolicyUrl(frame_url);
      entry.url = SanitizeNetworkUrl(chosen);
      entry.status = info.http_status_code;
      if (info.net_error != net::OK) {
        entry.net_error =
            ClipBytes(net::ErrorToShortString(info.net_error), kMaxNetErrorBytes);
      }
      entry.resource_type = ResourceTypeName(info.request_destination);
      entry.duration_ms = duration_ms;
    }
    if (entry.failed) ++Counts().failed;
    if (entry.slow) ++Counts().slow;
    entries_.push_back(std::move(entry));
    ++Counts().captured;
    if (entries_.size() > kNetworkRingSize) {
      entries_.pop_front();
      ++Counts().evicted;
    }
  }

  base::DictValue Delta(uint64_t after,
                        std::optional<double> generation,
                        size_t limit,
                        Profile* profile,
                        bool allow_file_pages) const {
    const bool reset =
        (generation && *generation != static_cast<double>(generation_)) ||
        after > last_seq_;
    if (reset) {
      after = 0;
    }
    const uint64_t first =
        entries_.empty() ? last_seq_ + 1 : entries_.front().seq;
    const uint64_t from = std::max(after + 1, first);
    base::ListValue list;
    uint64_t next = after;
    size_t failed = 0;
    size_t slow = 0;
    size_t withheld = 0;
    for (const NetworkEntry& entry : entries_) {
      if (entry.seq < from) {
        continue;
      }
      if (list.size() >= limit) {
        break;
      }
      next = entry.seq;
      const bool plugin_blocked =
          !allow_file_pages &&
          (entry.plugin_restricted ||
           (entry.frame_url.is_valid() &&
            (entry.frame_url.SchemeIsFile() ||
             CliPluginRefusedUrl(entry.frame_url))));
      const bool now_withheld =
          entry.withheld || plugin_blocked ||
          (profile && entry.frame_url.is_valid() &&
           !IsInspectionAllowed(profile, entry.frame_url));
      if (now_withheld) {
        ++withheld;
        continue;
      }
      failed += entry.failed ? 1 : 0;
      slow += entry.slow ? 1 : 0;
      list.Append(
          base::DictValue()
              .Set("seq", static_cast<double>(entry.seq))
              .Set("time", entry.time)
              .Set("method", entry.method)
              .Set("url", entry.url)
              .Set("status", entry.status)
              .Set("netError", entry.net_error)
              .Set("resourceType", entry.resource_type)
              .Set("durationMs", static_cast<double>(entry.duration_ms))
              .Set("mainFrame", entry.main_frame)
              .Set("failed", entry.failed)
              .Set("slow", entry.slow));
    }
    const uint64_t dropped = after + 1 < first ? first - (after + 1) : 0;
    return base::DictValue()
        .Set("entries", std::move(list))
        .Set("generation", static_cast<double>(generation_))
        .Set("reset", reset)
        .Set("next", static_cast<double>(next))
        .Set("last", static_cast<double>(last_seq_))
        .Set("dropped", static_cast<double>(dropped))
        .Set("withheld", static_cast<int>(withheld))
        .Set("failed", static_cast<int>(failed))
        .Set("slow", static_cast<int>(slow))
        .Set("more", next < last_seq_);
  }

 private:
  explicit NetworkRing(content::WebContents* contents)
      : content::WebContentsObserver(contents),
        content::WebContentsUserData<NetworkRing>(*contents),
        generation_(++LastGeneration()) {
    ++Counts().rings;
  }
  friend class content::WebContentsUserData<NetworkRing>;

  std::deque<NetworkEntry> entries_;
  uint64_t last_seq_ = 0;
  const uint64_t generation_;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(NetworkRing);

class NetworkRingWatcher : public BrowserCollectionObserver,
                           public TabStripModelObserver {
 public:
  static NetworkRingWatcher& Get() {
    static base::NoDestructor<NetworkRingWatcher> watcher;
    return *watcher;
  }

  void Start() {
    if (started_) {
      return;
    }
    started_ = true;
    GlobalBrowserCollection* browsers = GlobalBrowserCollection::GetInstance();
    observation_.Observe(browsers);
    browsers->ForEach([this](BrowserWindowInterface* browser) {
      Watch(browser);
      return true;
    });
  }

  void OnBrowserCreated(BrowserWindowInterface* browser) override {
    Watch(browser);
  }

  void OnBrowserClosed(BrowserWindowInterface* browser) override {
    if (TabStripModel* model = browser->GetTabStripModel()) {
      model->RemoveObserver(this);
    }
  }

  void OnTabStripModelChanged(
      TabStripModel* model,
      const TabStripModelChange& change,
      const TabStripSelectionChange& selection) override {
    if (change.type() == TabStripModelChange::kInserted) {
      for (const auto& added : change.GetInsert()->contents) {
        WatchNetworkOf(added.contents);
      }
    } else if (change.type() == TabStripModelChange::kReplaced) {
      WatchNetworkOf(change.GetReplace()->new_contents);
    }
  }

 private:
  friend class base::NoDestructor<NetworkRingWatcher>;
  NetworkRingWatcher() = default;

  void Watch(BrowserWindowInterface* browser) {
    TabStripModel* model = browser->GetTabStripModel();
    if (!model) {
      return;
    }
    model->AddObserver(this);
    for (int i = 0; i < model->count(); ++i) {
      WatchNetworkOf(model->GetWebContentsAt(i));
    }
  }

  bool started_ = false;
  base::ScopedObservation<BrowserCollection, BrowserCollectionObserver>
      observation_{this};
};

}

std::string SanitizeNetworkUrl(const GURL& url) {
  if (!url.is_valid()) {
    return std::string();
  }
  if (url.SchemeIsHTTPOrHTTPS() || url.SchemeIsWSOrWSS() ||
      url.SchemeIsFile()) {
    return StripAndClipUrl(url);
  }
  if (url.SchemeIsBlob() || url.SchemeIsFileSystem()) {
    const url::Origin origin = url::Origin::Create(url);
    return ClipBytes(std::string(url.scheme()) + ":" +
                         (origin.opaque() ? std::string() : origin.Serialize()),
                     kMaxUrlBytes);
  }
  return ClipBytes(std::string(url.scheme()) + ":", kMaxUrlBytes);
}

bool ShouldRecordNetworkLoad(int net_error,
                             int http_status_code,
                             int64_t duration_ms) {
  return net_error != net::OK || http_status_code >= 400 ||
         duration_ms >= kSlowNetworkRequestMs;
}

void InstallCliNetworkRing() {
  NetworkRingWatcher::Get().Start();
}

void WatchNetworkOf(content::WebContents* contents) {
  if (contents && !contents->IsBeingDestroyed() &&
      !contents->GetBrowserContext()->IsOffTheRecord()) {
    NetworkRing::CreateForWebContents(contents);
  }
}

NetworkRingCursor CurrentNetworkCursor(content::WebContents* contents) {
  NetworkRingCursor cursor;
  if (CliReadRefusal(contents, true).has_value()) {
    return cursor;
  }
  WatchNetworkOf(contents);
  if (const NetworkRing* ring = NetworkRing::FromWebContents(contents)) {
    cursor.seq = ring->last_seq();
    cursor.generation = static_cast<double>(ring->generation());
  }
  return cursor;
}

base::expected<base::DictValue, std::string> NetworkDelta(
    content::WebContents* contents,
    uint64_t after,
    std::optional<double> generation,
    size_t limit,
    bool allow_file_pages) {
  if (std::optional<std::string> refused =
          CliReadRefusal(contents, allow_file_pages)) {
    return base::unexpected("ardia: " + *refused);
  }
  ++Counts().reads;
  WatchNetworkOf(contents);
  const NetworkRing* ring = NetworkRing::FromWebContents(contents);
  if (!ring) {
    return base::unexpected("ardia: this tab keeps no network ring");
  }
  Profile* profile = Profile::FromBrowserContext(contents->GetBrowserContext());
  base::DictValue out = ring->Delta(
      after, generation, std::clamp<size_t>(limit, 1, kNetworkDeltaMax),
      profile, allow_file_pages);
  if (!allow_file_pages) {
    out.Set("allowFilePages", false);
  }
  return out;
}

base::DictValue NetworkRingTotals() {
  const NetworkRingCounts& counts = Counts();
  return base::DictValue()
      .Set("captured", Clamped(counts.captured))
      .Set("evicted", Clamped(counts.evicted))
      .Set("reads", Clamped(counts.reads))
      .Set("rings", Clamped(counts.rings))
      .Set("slow", Clamped(counts.slow))
      .Set("failed", Clamped(counts.failed));
}

}

AC_ARGS_CALL(ac_cli_network_delta) {
  ardia::Reply out = call.TakeReply();
  std::optional<int> tab = call.args().FindInt("tab");
  content::WebContents* contents = tab ? ardia::TabWithId(*tab) : nullptr;
  if (!contents) {
    return out.Error("no such tab");
  }
  constexpr double kMaxWatermark = 9007199254740991.0;
  const auto read_whole = [&](const char* key,
                              std::optional<double>* target) -> bool {
    const base::Value* value = call.args().Find(key);
    if (!value) {
      return true;
    }
    if (!(value->is_int() || value->is_double())) {
      return false;
    }
    const double number = value->GetDouble();
    if (number < 0 || number > kMaxWatermark ||
        number != static_cast<double>(static_cast<uint64_t>(number))) {
      return false;
    }
    *target = number;
    return true;
  };
  std::optional<double> after;
  std::optional<double> generation;
  size_t limit = ardia::kNetworkDeltaMax;
  bool allow_file_pages = true;
  if (!read_whole("after", &after) || !read_whole("generation", &generation)) {
    return out.Error("bad watermark, generation or limit");
  }
  if (const base::Value* value = call.args().Find("limit")) {
    if (!value->is_int()) {
      return out.Error("bad watermark, generation or limit");
    }
    const int n = value->GetInt();
    if (n < 1 || n > static_cast<int>(ardia::kNetworkDeltaMax)) {
      return out.Error("bad watermark, generation or limit");
    }
    limit = static_cast<size_t>(n);
  }
  if (const base::Value* value = call.args().Find("allowFilePages")) {
    if (!value->is_bool()) {
      return out.Error("allowFilePages must be true or false");
    }
    allow_file_pages = value->GetBool();
  }
  base::expected<base::DictValue, std::string> delta = ardia::NetworkDelta(
      contents, after ? static_cast<uint64_t>(*after) : 0, generation, limit,
      allow_file_pages);
  if (!delta.has_value()) {
    return out.Error(delta.error());
  }
  out.Send(std::move(delta.value()));
}
