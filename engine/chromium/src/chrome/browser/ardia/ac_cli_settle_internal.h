// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_SETTLE_INTERNAL_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_SETTLE_INTERNAL_H_

#include <cstddef>
#include <cstdint>
#include <map>
#include <optional>
#include <string>

#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_engine.h"

namespace content {
class WebContents;
}

namespace ardia {

class CdpSession;

struct SettleArgs {
  std::string owner;
  base::TimeDelta timeout = base::Seconds(10);
  base::TimeDelta quiet = base::Milliseconds(500);
  base::TimeDelta long_request = base::Seconds(10);
  int max_inflight = 0;
  bool idle = true;
  bool frame = true;
  bool allow_file_pages = true;
  base::OnceClosure on_armed;
  base::OnceCallback<void(base::TimeDelta)>* release_out = nullptr;
};

struct SettleSummary {
  bool settled = false;
  int64_t waited_ms = 0;
  const char* waiting_on = nullptr;
  int pending_navigations = 0;
  int navigations_seen = 0;
  int inflight = 0;
  int long_lived = 0;
  int requests_seen = 0;
  bool network_tracked = true;
  uint64_t events_dropped = 0;
  std::string idle;
  std::string frame;
  int loops = 0;
  std::optional<int64_t> quiet_at_ms;
  int64_t idle_ms = 0;
  int64_t frame_ms = 0;
  bool allow_file_pages = true;
};

inline constexpr size_t kMaxSettleRequests = 1024;
inline constexpr size_t kMaxSettleSessions = 32;

class SettleRequests {
 public:
  SettleRequests();
  SettleRequests(const SettleRequests&) = delete;
  SettleRequests& operator=(const SettleRequests&) = delete;
  ~SettleRequests();

  bool Attach(const std::string& parent, const std::string& child);
  size_t Detach(const std::string& session);
  bool Add(const std::string& session,
           const std::string& request,
           base::TimeTicks now);
  bool Contains(const std::string& session, const std::string& request) const;
  bool Tracks(const std::string& session) const {
    return session.empty() || parents_.contains(session);
  }
  bool Finish(const std::string& session, const std::string& request);
  int Count(base::TimeDelta long_request,
            int* long_lived,
            std::optional<base::TimeTicks>* next_expiry = nullptr) const;
  size_t size() const { return size_; }
  size_t sessions() const { return parents_.size(); }
  bool overflowed() const { return overflowed_; }
  void SetupStarted(const std::string& session, int steps = 1);
  bool SetupAnswered(const std::string& session, bool succeeded);
  bool SetupPending() const { return !setup_pending_.empty(); }

 private:
  std::map<std::string, std::map<std::string, base::TimeTicks>> by_session_;
  std::map<std::string, std::string> parents_;
  std::map<std::string, int> setup_pending_;
  size_t size_ = 0;
  bool overflowed_ = false;
};

base::DictValue SettleAutoAttachParams();
using SettleStepDone =
    base::RepeatingCallback<void(std::string session,
                                 base::expected<base::DictValue, std::string>)>;

bool AttachSettleChild(CdpSession* cdp,
                       SettleRequests& requests,
                       const std::string& session,
                       const base::DictValue& params,
                       SettleStepDone step_done);
base::DictValue SettleWorldParams(const std::string& frame_token);
base::DictValue SettleIdleEvalParams(int context);
int CountSettleInflight(const std::map<std::string, base::TimeTicks>& inflight,
                        base::TimeDelta long_request,
                        int* long_lived,
                        std::optional<base::TimeTicks>* next_expiry = nullptr);
base::DictValue BuildSettleDict(const SettleSummary& summary);
const char* SettleWaitingOn(bool settled,
                            bool loading,
                            bool network_busy,
                            bool idle_phase,
                            bool frame_phase);
using SettleDone =
    base::OnceCallback<void(base::expected<base::DictValue, std::string>)>;

std::string SettleFrameToken(content::WebContents* contents);
void StartSettleOp(content::WebContents* contents, SettleArgs args, Reply out);
base::ScopedClosureRunner StartSettleOpCallback(content::WebContents* contents,
                                                SettleArgs args,
                                                SettleDone done);

}

#endif
