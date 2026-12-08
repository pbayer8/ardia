#pragma once
#include <map>
#include <memory>
#include "content/public/browser/render_frame_host.h"

namespace content {

template <typename T>
class DocumentUserData {
 public:
  explicit DocumentUserData(RenderFrameHost*) {}
  virtual ~DocumentUserData() = default;
  static std::map<RenderFrameHost*, std::unique_ptr<T>>& Store() {
    static std::map<RenderFrameHost*, std::unique_ptr<T>> map;
    return map;
  }
  static T* GetForCurrentDocument(RenderFrameHost* rfh) {
    auto it = Store().find(rfh);
    return it == Store().end() ? nullptr : it->second.get();
  }
  static T* GetOrCreateForCurrentDocument(RenderFrameHost* rfh) {
    auto& ptr = Store()[rfh];
    if (!ptr) ptr.reset(new T(rfh));
    return ptr.get();
  }
};

#define DOCUMENT_USER_DATA_KEY_DECL() [[maybe_unused]] static int kDocDataKey
#define DOCUMENT_USER_DATA_KEY_IMPL(Type) [[maybe_unused]] int Type::kDocDataKey = 0

}
