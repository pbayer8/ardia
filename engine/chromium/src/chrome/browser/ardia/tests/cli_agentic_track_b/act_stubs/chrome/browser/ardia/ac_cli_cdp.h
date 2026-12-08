#pragma once
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>
#include "base/functional/callback.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "base/values.h"

namespace content {
class WebContents;
}

namespace ardia {

using CdpResult = base::expected<base::DictValue, std::string>;
using CdpDone = base::OnceCallback<void(CdpResult)>;
using CdpEventSink = base::RepeatingCallback<
    void(const std::string&, base::DictValue, const std::string&, size_t, bool)>;

struct CdpAccess {
  bool local_files = false;
  bool allow_file_pages = true;
  size_t max_event_bytes = 16 * 1024 * 1024;
  size_t max_reply_bytes = 256 * 1024 * 1024;
  size_t max_queued_bytes = 256 * 1024 * 1024;
};

inline constexpr base::TimeDelta kCdpStepDeadline = base::Seconds(10);

struct SentActCdp {
  std::string method;
  base::DictValue params;
  CdpDone done;
};

struct FakeActCdp {
  std::vector<SentActCdp> sent;
  CdpEventSink event_sink;
};

inline FakeActCdp*& ActiveFakeActCdp() {
  static FakeActCdp* active = nullptr;
  return active;
}

class CdpSession {
 public:
  static std::unique_ptr<CdpSession> Attach(content::WebContents*,
                                            CdpAccess,
                                            std::string*) {
    return std::make_unique<CdpSession>();
  }
  void Send(std::string_view method,
            base::DictValue params,
            CdpDone done,
            std::string_view = {},
            std::optional<base::TimeDelta> = kCdpStepDeadline) {
    if (FakeActCdp* env = ActiveFakeActCdp()) {
      env->sent.push_back({std::string(method), std::move(params), std::move(done)});
    }
  }
  void SetEventSink(CdpEventSink sink) {
    if (FakeActCdp* env = ActiveFakeActCdp()) {
      env->event_sink = std::move(sink);
    }
  }
  void SetClosedCallback(base::OnceCallback<void(std::string)>) {}
  uint64_t TakeDroppedEvents() { return 0; }
};

}
