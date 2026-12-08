#pragma once
#include <cstdint>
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
inline constexpr std::string_view kCdpReplyOverCap =
    " bytes, over the most a socket line carries";

inline bool CdpReplyOverCap(std::string_view error) {
  return error.find(kCdpReplyOverCap) != std::string_view::npos;
}

class CdpSession {
 public:
  static std::vector<std::string>& Forwarded() {
    static std::vector<std::string> forwarded;
    return forwarded;
  }
  static std::optional<std::string>& NextError() {
    static std::optional<std::string> error;
    return error;
  }
  static bool& HoldNext() {
    static bool hold = false;
    return hold;
  }
  static std::optional<CdpDone>& Held() {
    static std::optional<CdpDone> held;
    return held;
  }
  static std::unique_ptr<CdpSession> Attach(content::WebContents*,
                                            CdpAccess,
                                            std::string*) {
    return std::make_unique<CdpSession>();
  }
  void Send(std::string_view method,
            base::DictValue,
            CdpDone done,
            std::string_view = {},
            std::optional<base::TimeDelta> = kCdpStepDeadline) {
    Forwarded().emplace_back(method);
    if (std::exchange(HoldNext(), false)) {
      Held() = std::move(done);
      return;
    }
    if (std::optional<std::string> error = std::exchange(NextError(), std::nullopt)) {
      std::move(done).Run(base::unexpected(*error));
      return;
    }
    std::move(done).Run(base::DictValue().Set("data", std::string("uncapped")));
  }
  void SetEventSink(CdpEventSink) {}
  void SetClosedCallback(base::OnceCallback<void(std::string)>) {}
  uint64_t TakeDroppedEvents() { return 0; }
};

}
