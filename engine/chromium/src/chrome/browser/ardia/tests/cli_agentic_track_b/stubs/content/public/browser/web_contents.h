#pragma once
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <typeindex>
#include <vector>
#include "base/containers/span.h"
#include "base/functional/callback.h"
#include "base/memory/scoped_refptr.h"
#include "base/termination_status.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "base/unguessable_token.h"
#include "content/public/browser/browser_context.h"
#include "third_party/blink/public/mojom/devtools/console_message.mojom.h"
#include "third_party/blink/public/mojom/loader/resource_load_info.mojom.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace content {

struct GlobalRequestID {
  int child_id = 0;
  int request_id = 0;
};

class Page {};

class RenderProcessHost {};

class RenderWidgetHost {
 public:
  std::vector<base::OnceCallback<void(bool)>> redraw_callbacks;
  void ForceRedrawAndNotifyPresentation(base::OnceCallback<void(bool)> cb) {
    redraw_callbacks.push_back(std::move(cb));
  }
};

class RenderFrameHost {
 public:
  enum class FrameIterationAction { kContinue, kSkipChildren, kStop };
  std::string token;
  GURL url;
  std::optional<url::Origin> origin;
  RenderFrameHost* parent = nullptr;
  bool live = true;
  bool cross_process = false;
  bool primary_main = true;
  void* web_ui = nullptr;
  BrowserContext default_ctx;
  BrowserContext* browser_context = &default_ctx;
  RenderWidgetHost widget;
  RenderProcessHost* process = nullptr;
  std::vector<RenderFrameHost*> children;
  std::vector<base::OnceCallback<void(bool)>> visual_callbacks;

  base::UnguessableToken GetDevToolsFrameToken() const {
    return base::UnguessableToken(token);
  }
  const GURL& GetLastCommittedURL() const { return url; }
  url::Origin GetLastCommittedOrigin() const {
    return origin ? *origin : url::Origin::Create(url);
  }
  bool IsRenderFrameLive() const { return live; }
  bool IsInPrimaryMainFrame() const { return primary_main; }
  void* GetWebUI() const { return web_ui; }
  BrowserContext* GetBrowserContext() const { return browser_context; }
  RenderFrameHost* GetParentOrOuterDocument() const { return parent; }
  bool IsCrossProcessSubframe() const { return cross_process; }
  RenderWidgetHost* GetRenderWidgetHost() { return &widget; }
  RenderProcessHost* GetProcess() { return process; }
  void InsertVisualStateCallback(base::OnceCallback<void(bool)> cb) {
    visual_callbacks.push_back(std::move(cb));
  }
  template <typename Fn>
  void ForEachRenderFrameHost(Fn&& fn) {
    fn(this);
    for (RenderFrameHost* child : children) {
      child->ForEachRenderFrameHost(fn);
    }
  }
  template <typename Fn>
  void ForEachRenderFrameHostWithAction(Fn&& fn) {
    FrameIterationAction act = fn(this);
    if (act != FrameIterationAction::kContinue) return;
    for (RenderFrameHost* child : children) {
      if (Visit(child, fn) == FrameIterationAction::kStop) return;
    }
  }
 private:
  template <typename Fn>
  static FrameIterationAction Visit(RenderFrameHost* node, Fn&& fn) {
    FrameIterationAction act = fn(node);
    if (act == FrameIterationAction::kStop) return act;
    if (act == FrameIterationAction::kSkipChildren) return FrameIterationAction::kContinue;
    for (RenderFrameHost* child : node->children) {
      if (Visit(child, fn) == FrameIterationAction::kStop) return FrameIterationAction::kStop;
    }
    return FrameIterationAction::kContinue;
  }
};

enum class Visibility { HIDDEN, OCCLUDED, VISIBLE };

enum class CopyFromSurfaceError {
  kNotImplemented,
  kFrameGone,
  kTimeout,
  kEmbeddingTokenChanged,
  kVizSentEmptyBitmap,
  kUnknownVizError,
  kUnknown,
};

struct StubImageInfo {
  int w = 0;
  int h = 0;
  int width() const { return w; }
  int height() const { return h; }
};

struct StubBitmap {
  int w = 0;
  int h = 0;
  size_t stride_bytes = 0;
  std::vector<uint32_t> pixels;
  StubImageInfo info() const { return {w, h}; }
  int bytesPerPixel() const { return 4; }
  bool tryAllocPixels(const StubImageInfo& i) {
    if (i.w <= 0 || i.h <= 0) return false;
    allocN32Pixels(i.w, i.h);
    return true;
  }
  bool readPixels(const StubImageInfo& dst_info,
                  void* dst_pixels,
                  size_t dst_row_bytes,
                  int src_x,
                  int src_y) const {
    if (!dst_pixels || drawsNothing() || pixels.empty()) return false;
    const int copy_w = std::min(dst_info.w, w - src_x);
    const int copy_h = std::min(dst_info.h, h - src_y);
    if (copy_w <= 0 || copy_h <= 0) return false;
    const auto* src_bytes = reinterpret_cast<const uint8_t*>(pixels.data());
    auto* dst_bytes = static_cast<uint8_t*>(dst_pixels);
    for (int y = 0; y < copy_h; ++y) {
      std::memcpy(dst_bytes + static_cast<size_t>(y) * dst_row_bytes,
                  src_bytes + static_cast<size_t>(src_y + y) * rowBytes() +
                      static_cast<size_t>(src_x) * 4,
                  static_cast<size_t>(copy_w) * 4);
    }
    return true;
  }
  void allocN32Pixels(int width, int height) {
    w = width;
    h = height;
    stride_bytes = static_cast<size_t>(std::max(0, width)) * 4;
    pixels.assign(static_cast<size_t>(std::max(0, width)) *
                      static_cast<size_t>(std::max(0, height)),
                  0xFF000000u);
  }
  bool drawsNothing() const { return w <= 0 || h <= 0; }
  int width() const { return w; }
  int height() const { return h; }
  size_t rowBytes() const {
    return stride_bytes > 0 ? stride_bytes : static_cast<size_t>(std::max(0, w)) * 4;
  }
  size_t computeByteSize() const { return rowBytes() * static_cast<size_t>(std::max(0, h)); }
  void* getPixels() { return pixels.empty() ? nullptr : pixels.data(); }
  const void* getPixels() const { return pixels.empty() ? nullptr : pixels.data(); }
  const uint8_t* getAddr8(int x, int y) const {
    if (pixels.empty() || y < 0 || y >= h || x < 0) return nullptr;
    return reinterpret_cast<const uint8_t*>(pixels.data()) +
           static_cast<size_t>(y) * rowBytes() + static_cast<size_t>(x);
  }
  uint32_t getColor(int x, int y) const {
    if (pixels.empty() || x < 0 || x >= w || y < 0 || y >= h) return 0;
    const uint8_t* row =
        reinterpret_cast<const uint8_t*>(pixels.data()) + static_cast<size_t>(y) * rowBytes();
    uint32_t px = 0;
    std::memcpy(&px, row + static_cast<size_t>(x) * 4, 4);
    return px;
  }
};

struct CopyFromSurfaceSuccess {
  StubBitmap bitmap;
};

using CopyFromSurfaceResult =
    base::expected<CopyFromSurfaceSuccess, CopyFromSurfaceError>;

class RenderWidgetHostView {
 public:
  double dsf = 1.0;
  gfx::Rect view_bounds{0, 0, 1280, 720};
  std::vector<std::pair<gfx::Rect, gfx::Size>> copy_requests;
  std::function<CopyFromSurfaceResult(const gfx::Rect&, const gfx::Size&)>
      copy_handler;
  double GetDeviceScaleFactor() const { return dsf; }
  gfx::Rect GetViewBounds() const { return view_bounds; }
  void CopyFromSurface(
      const gfx::Rect& source,
      const gfx::Size& output,
      base::TimeDelta,
      base::OnceCallback<void(const CopyFromSurfaceResult&)> cb) {
    copy_requests.push_back({source, output});
    if (copy_handler) {
      std::move(cb).Run(copy_handler(source, output));
    } else {
      CopyFromSurfaceSuccess ok;
      ok.bitmap.allocN32Pixels(output.width(), output.height());
      std::move(cb).Run(ok);
    }
  }
};

class NavigationHandle {
 public:
  int64_t id = 1;
  bool same_doc = false;
  bool committed = true;
  bool primary_main = true;
  RenderFrameHost* frame = nullptr;
  GURL url;
  int64_t GetNavigationId() const { return id; }
  bool IsSameDocument() const { return same_doc; }
  bool HasCommitted() const { return committed; }
  bool IsInPrimaryMainFrame() const { return primary_main; }
  RenderFrameHost* GetRenderFrameHost() const { return frame; }
  const GURL& GetURL() const { return url; }
};

class WebContentsObserver;

struct UserDataHolder {
  virtual ~UserDataHolder() = default;
};

class WebContents {
 public:
  RenderFrameHost* main_frame = nullptr;
  RenderFrameHost* focused_frame = nullptr;
  RenderWidgetHostView view;
  BrowserContext default_ctx;
  BrowserContext* browser_context = &default_ctx;
  GURL visible_url;
  GURL committed_url;
  std::u16string title;
  bool destroyed = false;
  bool loading = false;
  void* web_ui = nullptr;
  Visibility visibility = Visibility::VISIBLE;
  std::vector<WebContentsObserver*> observers;
  std::map<std::type_index, std::unique_ptr<UserDataHolder>> user_data;

  ~WebContents() {
    destroyed = true;
    NotifyDestroyed();
    user_data.clear();
  }

  RenderFrameHost* GetPrimaryMainFrame() { return main_frame; }
  static WebContents* FromRenderFrameHost(RenderFrameHost*) { return nullptr; }
  RenderFrameHost* GetFocusedFrame() { return focused_frame ? focused_frame : main_frame; }
  RenderWidgetHostView* GetRenderWidgetHostView() { return &view; }
  BrowserContext* GetBrowserContext() { return browser_context; }
  void* GetWebUI() const { return web_ui; }
  const GURL& GetVisibleURL() const { return visible_url; }
  const GURL& GetLastCommittedURL() const { return committed_url; }
  const std::u16string& GetTitle() const { return title; }
  bool IsBeingDestroyed() const { return destroyed; }
  bool IsLoading() const { return loading; }
  Visibility GetVisibility() const { return visibility; }
  base::ScopedClosureRunner IncrementCapturerCount(const gfx::Size&, bool, bool, bool) {
    return base::ScopedClosureRunner();
  }
  void AddObserver(WebContentsObserver* o) { observers.push_back(o); }
  void RemoveObserver(WebContentsObserver* o) {
    observers.erase(std::remove(observers.begin(), observers.end(), o),
                    observers.end());
  }
  void NotifyDestroyed();
  void NotifyDidFinishNavigation(NavigationHandle* nav);
  void NotifyRenderFrameCreated(RenderFrameHost* rfh);
  void NotifyRenderFrameDeleted(RenderFrameHost* rfh);
  void NotifyRenderFrameHostChanged(RenderFrameHost* old_host,
                                    RenderFrameHost* new_host);
  void NotifyResourceLoadComplete(RenderFrameHost* rfh,
                                  const GlobalRequestID& id,
                                  const GURL& original_url,
                                  const blink::mojom::ResourceLoadInfo& info);
  void NotifyConsoleMessage(RenderFrameHost* source,
                            blink::mojom::ConsoleMessageLevel level,
                            const std::u16string& message,
                            int32_t line_no,
                            const std::u16string& source_id);
};

class WebContentsObserver {
 public:
  explicit WebContentsObserver(WebContents* contents = nullptr) { Observe(contents); }
  virtual ~WebContentsObserver() { Observe(nullptr); }
  WebContents* web_contents() const { return contents_; }
  void Observe(WebContents* contents) {
    if (contents_) contents_->RemoveObserver(this);
    contents_ = contents;
    if (contents_) contents_->AddObserver(this);
  }
  virtual void DidStartNavigation(NavigationHandle*) {}
  virtual void DidRedirectNavigation(NavigationHandle*) {}
  virtual void ReadyToCommitNavigation(NavigationHandle*) {}
  virtual void DidFinishNavigation(NavigationHandle*) {}
  virtual void DidStartLoading() {}
  virtual void DidStopLoading() {}
  virtual void PrimaryPageChanged(Page&) {}
  virtual void RenderFrameCreated(RenderFrameHost*) {}
  virtual void RenderFrameDeleted(RenderFrameHost*) {}
  virtual void RenderFrameHostChanged(RenderFrameHost*, RenderFrameHost*) {}
  virtual void OnVisibilityChanged(Visibility) {}
  virtual void WebContentsDestroyed() {}
  virtual void PrimaryMainFrameRenderProcessGone(base::TerminationStatus) {}
  virtual void ResourceLoadComplete(RenderFrameHost*,
                                    const GlobalRequestID&,
                                    const GURL&,
                                    const blink::mojom::ResourceLoadInfo&) {}
  virtual void OnDidAddMessageToConsole(RenderFrameHost*,
                                        blink::mojom::ConsoleMessageLevel,
                                        const std::u16string&,
                                        int32_t,
                                        const std::u16string&,
                                        const std::optional<std::u16string>&) {}
 private:
  WebContents* contents_ = nullptr;
};

inline void WebContents::NotifyDestroyed() {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->WebContentsDestroyed();
    }
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->Observe(nullptr);
    }
  }
}

inline void WebContents::NotifyDidFinishNavigation(NavigationHandle* nav) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->DidFinishNavigation(nav);
    }
  }
}

inline void WebContents::NotifyRenderFrameCreated(RenderFrameHost* rfh) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->RenderFrameCreated(rfh);
    }
  }
}

inline void WebContents::NotifyRenderFrameDeleted(RenderFrameHost* rfh) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->RenderFrameDeleted(rfh);
    }
  }
}

inline void WebContents::NotifyRenderFrameHostChanged(
    RenderFrameHost* old_host,
    RenderFrameHost* new_host) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->RenderFrameHostChanged(old_host, new_host);
    }
  }
}

inline void WebContents::NotifyResourceLoadComplete(
    RenderFrameHost* rfh,
    const GlobalRequestID& id,
    const GURL& original_url,
    const blink::mojom::ResourceLoadInfo& info) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->ResourceLoadComplete(rfh, id, original_url, info);
    }
  }
}

inline void WebContents::NotifyConsoleMessage(
    RenderFrameHost* source,
    blink::mojom::ConsoleMessageLevel level,
    const std::u16string& message,
    int32_t line_no,
    const std::u16string& source_id) {
  auto copy = observers;
  for (WebContentsObserver* o : copy) {
    if (std::find(observers.begin(), observers.end(), o) != observers.end()) {
      o->OnDidAddMessageToConsole(source, level, message, line_no, source_id,
                                  std::nullopt);
    }
  }
}

template <typename T>
class WebContentsUserData : public UserDataHolder {
 public:
  explicit WebContentsUserData(WebContents&) {}
  WebContentsUserData() = default;
  static void CreateForWebContents(WebContents* contents) {
    if (!contents) return;
    auto key = std::type_index(typeid(T));
    if (contents->user_data.find(key) == contents->user_data.end()) {
      contents->user_data[key] = std::unique_ptr<T>(new T(contents));
    }
  }
  static T* FromWebContents(WebContents* contents) {
    if (!contents) return nullptr;
    auto it = contents->user_data.find(std::type_index(typeid(T)));
    return it == contents->user_data.end() ? nullptr : static_cast<T*>(it->second.get());
  }
};

class HostZoomMap {
 public:
  static double GetZoomLevel(WebContents*) { return 0.0; }
};

class DevToolsAgentHostClient {
 public:
  virtual ~DevToolsAgentHostClient() = default;
  virtual void DispatchProtocolMessage(class DevToolsAgentHost*, base::span<const uint8_t>) = 0;
  virtual void AgentHostClosed(class DevToolsAgentHost*) = 0;
  virtual bool MayAttachToURL(const GURL&, bool) { return true; }
  virtual bool MayAttachToRenderFrameHost(RenderFrameHost*) { return true; }
  virtual bool IsTrusted() { return false; }
  virtual bool MayReadLocalFiles() { return false; }
  virtual bool MayWriteLocalFiles() { return false; }
};

class DevToolsAgentHost {
 public:
  static inline constexpr char kTypePage[] = "page";
  static inline constexpr char kTypeTab[] = "tab";
  WebContents* contents = nullptr;
  std::string type = kTypePage;
  std::string id = "target-1";
  std::function<void(DevToolsAgentHostClient*, std::string_view)> on_message;
  bool attached = false;
  int ref_count = 0;
  void AddRef() { ++ref_count; }
  void Release() { --ref_count; }
  static inline DevToolsAgentHost* g_instance = nullptr;
  static scoped_refptr<DevToolsAgentHost> GetOrCreateFor(WebContents*) {
    return scoped_refptr<DevToolsAgentHost>(g_instance);
  }
  std::string GetType() const { return type; }
  std::string GetId() const { return id; }
  WebContents* GetWebContents() { return contents; }
  bool AttachClient(DevToolsAgentHostClient*) { attached = true; return true; }
  void DetachClient(DevToolsAgentHostClient*) { attached = false; }
  void DispatchProtocolMessage(DevToolsAgentHostClient* client,
                               base::span<const uint8_t> msg) {
    if (on_message) on_message(client, base::as_string_view(msg));
  }
};

#define WEB_CONTENTS_USER_DATA_KEY_DECL() [[maybe_unused]] static int kUserDataKey
#define WEB_CONTENTS_USER_DATA_KEY_IMPL(Type) [[maybe_unused]] int Type::kUserDataKey = 0

inline DevToolsAgentHost* ArdiaDevToolsAgentHostForId(const std::string&) { return nullptr; }

}
