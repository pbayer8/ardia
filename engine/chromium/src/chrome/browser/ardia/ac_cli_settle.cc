// Copyright 2026 Ardia. Apache-2.0.

#include <algorithm>
#include <cstdint>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
#include "base/memory/weak_ptr.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_settle_internal.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "ui/gfx/geometry/size.h"

namespace ardia {
namespace {

constexpr base::TimeDelta kIdleCap = base::Milliseconds(2000);
constexpr base::TimeDelta kFrameCap = base::Milliseconds(1000);
constexpr base::TimeDelta kRetryBackoff = base::Milliseconds(16);
constexpr base::TimeDelta kLoadingPoll = base::Milliseconds(150);

class SettleOp : public content::WebContentsObserver {
 public:
  static base::ScopedClosureRunner Start(content::WebContents* contents,
                                         SettleArgs args,
                                         SettleDone done) {
    SettleOp* op = new SettleOp(contents, std::move(args), std::move(done));
    base::WeakPtr<SettleOp> weak = op->weak_factory_.GetWeakPtr();
    op->Begin();
    return base::ScopedClosureRunner(
        base::BindOnce(&SettleOp::Fail, weak, std::string("cancelled")));
  }

  void DidStartNavigation(content::NavigationHandle* navigation) override {
    if (navigation->IsSameDocument()) {
      return;
    }
    if (navigation->IsInPrimaryMainFrame()) {
      InvalidateWorld();
    }
    navigations_.insert(navigation->GetNavigationId());
    ++navigations_seen_;
    Restart();
  }

  void DidFinishNavigation(content::NavigationHandle* navigation) override {
    navigations_.erase(navigation->GetNavigationId());
    if (navigation->HasCommitted()) {
      if (!navigation->IsSameDocument() && navigation->IsInPrimaryMainFrame()) {
        InvalidateWorld();
        PolicyChanged();
        if (finished_) {
          return;
        }
        return Restart();
      }
      PolicyChanged();
      if (finished_) {
        return;
      }
    }
    ScheduleQuiet();
  }

  void DidStartLoading() override { Restart(); }

  void DidStopLoading() override { ScheduleQuiet(); }

  void WebContentsDestroyed() override { Fail("the tab closed"); }

  void PrimaryMainFrameRenderProcessGone(
      base::TerminationStatus status) override {
    Fail("the page's process went away");
  }

  ~SettleOp() override {
    if (op_id_) {
      FinishCliOp(op_id_);
    }
  }

 private:
  enum class Phase { kQuiet, kIdle, kFrame };

  SettleOp(content::WebContents* contents, SettleArgs args, SettleDone done)
      : content::WebContentsObserver(contents),
        args_(std::move(args)),
        done_(std::move(done)) {}

  void Begin() {
    ++CliCounts().settles;
    started_ = base::TimeTicks::Now();
    content::WebContents* contents = web_contents();
    if (auto refused = CliReadRefusal(contents, args_.allow_file_pages)) {
      return Fail(*refused);
    }
    if (!args_.owner.empty()) {
      op_id_ = RegisterCliOp(
          args_.owner, base::BindOnce(&SettleOp::Fail,
                                      weak_factory_.GetWeakPtr(),
                                      std::string("cancelled")));
    }
    drawing_ = contents->IncrementCapturerCount(gfx::Size(), true, false, false);
    policy_ = std::make_unique<CliPolicyWatch>(
        contents, base::BindRepeating(&SettleOp::PolicyChanged,
                                      weak_factory_.GetWeakPtr()));
    armed_ = args_.release_out != nullptr;
    if (armed_) {
      *args_.release_out =
          base::BindOnce(&SettleOp::Release, weak_factory_.GetWeakPtr());
    } else {
      deadline_.Start(FROM_HERE, args_.timeout,
                      base::BindOnce(&SettleOp::TimedOut, base::Unretained(this)));
    }
    std::string error;
    const CdpAccess access{.allow_file_pages = args_.allow_file_pages};
    cdp_ = CdpSession::Attach(contents, access, &error);
    if (!cdp_) {
      return Fail(error);
    }
    cdp_->SetEventSink(
        base::BindRepeating(&SettleOp::Event, weak_factory_.GetWeakPtr()));
    requests_.SetupStarted(std::string());
    cdp_->Send("Target.setAutoAttach", SettleAutoAttachParams(),
               base::BindOnce(&SettleOp::TrackingStep,
                              weak_factory_.GetWeakPtr(), std::string()));
    cdp_->Send("Network.enable", base::DictValue(),
               base::BindOnce(&SettleOp::NetworkOn, weak_factory_.GetWeakPtr()));
    if (args_.idle && !contents->IsLoading()) {
      const std::string frame_token = SettleFrameToken(web_contents());
      if (!frame_token.empty()) {
        warming_world_ = true;
        cdp_->Send(
            "Page.createIsolatedWorld", SettleWorldParams(frame_token),
            base::BindOnce(&SettleOp::WarmedWorld, weak_factory_.GetWeakPtr(),
                           world_epoch_, frame_token),
            {}, kIdleCap);
      }
    }
  }

  void InvalidateWorld() {
    ++world_epoch_;
    idle_context_.reset();
    idle_frame_token_.clear();
    warming_world_ = waiting_warm_world_ = false;
  }

  void WarmedWorld(uint64_t epoch, std::string frame_token, CdpResult result) {
    if (finished_ || epoch != world_epoch_) return;
    warming_world_ = false;
    std::optional<int> context =
        result.has_value() ? result->FindInt("executionContextId") : std::nullopt;
    if (context) {
      idle_context_ = *context;
      idle_frame_token_ = std::move(frame_token);
    }
    if (!waiting_warm_world_) return;
    waiting_warm_world_ = false;
    if (phase_ != Phase::kIdle || warm_attempt_ != attempt_) return;
    if (!context) return RequestFreshWorld(attempt_, idle_began_);
    EvalIdle(attempt_, idle_began_, *context, true);
  }

  void CheckArmed() {
    if (armed_ && network_ready_ && !requests_.SetupPending() &&
        args_.on_armed) {
      std::move(args_.on_armed).Run();
    }
  }

  void Release(base::TimeDelta timeout) {
    if (finished_ || !armed_) return;
    armed_ = false;
    started_ = base::TimeTicks::Now();
    if (timeout <= base::TimeDelta()) return TimedOut();
    deadline_.Start(FROM_HERE, timeout,
                    base::BindOnce(&SettleOp::TimedOut, base::Unretained(this)));
    ScheduleQuiet();
  }

  void PolicyChanged() {
    if (auto refused = CliReadRefusal(web_contents(), args_.allow_file_pages))
      Fail(*refused);
  }

  void TrackingStep(std::string session, CdpResult result) {
    network_incomplete_ |= !requests_.SetupAnswered(session, result.has_value());
    if (armed_) return CheckArmed();
    ScheduleQuiet();
  }
  void NetworkOn(CdpResult result) {
    if (!result.has_value()) network_incomplete_ = true;
    network_ready_ = true;
    if (armed_) return CheckArmed();
    ScheduleQuiet();
  }

  void Event(const std::string& method,
             base::DictValue params,
             const std::string& session,
             size_t bytes,
             bool cut) {
    if (finished_) {
      return;
    }
    const bool drained = DrainDropped();
    if (!drained && !requests_.Tracks(session)) {
      return;
    }
    const bool dropped = drained || cut;
    network_incomplete_ = network_incomplete_ || dropped;
    bool retried = dropped ? ResetToQuiet() : false;
    if (method == "Target.attachedToTarget") {
      network_incomplete_ |= !AttachSettleChild(
          cdp_.get(), requests_, session, params,
          base::BindRepeating(&SettleOp::TrackingStep,
                              weak_factory_.GetWeakPtr()));
      retried = ResetToQuiet() || retried;
      return ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
    }
    if (method == "Target.detachedFromTarget") {
      const std::string* child = params.FindString("sessionId");
      network_incomplete_ |= !child || child->empty();
      if ((child && requests_.Detach(*child) > 0) || dropped) {
        if (armed_) return CheckArmed();
        ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
      }
      return;
    }
    const std::string* request = params.FindString("requestId");
    if (!request) {
      if (dropped) {
        ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
      }
      return;
    }
    if (method == "Network.requestWillBeSent") {
      const std::string* type = params.FindString("type");
      if (type && (*type == "EventSource" || *type == "WebSocket")) {
        if (dropped) {
          ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
        }
        return;
      }
      if (!requests_.Contains(session, *request)) {
        ++requests_seen_;
        requests_.Add(session, *request, base::TimeTicks::Now());
        if (!dropped && phase_ == Phase::kQuiet && !quiet_since_ &&
            quiet_timer_.IsRunning()) {
          return;
        }
        if (ResetToQuiet()) retried = true;
        ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
        return;
      }
      if (dropped) ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
    } else if (method == "Network.loadingFinished" ||
               method == "Network.loadingFailed") {
      if (!requests_.Finish(session, *request)) {
        if (ResetToQuiet()) retried = true;
        ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
      } else {
        const bool still_busy =
            !dropped && phase_ == Phase::kQuiet && !quiet_since_ &&
            quiet_timer_.IsRunning() &&
            static_cast<int>(requests_.size()) > args_.max_inflight &&
            (base::TimeTicks::Now() - started_) < args_.long_request;
        if (!still_busy) {
          ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
        }
      }
    } else if (dropped) {
      ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
    }
  }

  bool Quiet(std::optional<base::TimeTicks>* next_expiry = nullptr) {
    int long_lived = 0;
    const bool loading = !navigations_.empty() || web_contents()->IsLoading();
    const int active = requests_.Count(args_.long_request, &long_lived,
                                       loading ? nullptr : next_expiry);
    return !loading && active <= args_.max_inflight &&
           !requests_.SetupPending();
  }

  bool ResetToQuiet() {
    quiet_since_.reset();
    quiet_timer_.Stop();
    waiting_warm_world_ = false;
    if (phase_ == Phase::kQuiet) {
      return false;
    }
    ++attempt_;
    ++loops_;
    phase_ = Phase::kQuiet;
    frame_timer_.Stop();
    return true;
  }

  void ScheduleQuiet(base::TimeDelta min_delay = base::TimeDelta()) {
    if (finished_ || !network_ready_ || armed_) {
      return;
    }
    if (std::optional<std::string> refused = CliTabRefusal(web_contents())) {
      return Fail(*refused);
    }
    if (DrainDropped()) {
      ResetToQuiet();
    }
    if (phase_ != Phase::kQuiet) {
      return;
    }
    const base::TimeTicks now = base::TimeTicks::Now();
    std::optional<base::TimeTicks> next_expiry;
    if (!Quiet(&next_expiry)) {
      quiet_since_.reset();
      const base::TimeDelta delay =
          next_expiry ? std::max(min_delay, *next_expiry - now)
                      : std::max(min_delay, kLoadingPoll);
      quiet_timer_.Start(FROM_HERE, delay,
                         base::BindOnce(&SettleOp::ScheduleQuiet,
                                        weak_factory_.GetWeakPtr(),
                                        base::TimeDelta()));
      return;
    }
    if (!quiet_since_) {
      quiet_since_ = now;
    }
    const base::TimeDelta elapsed = now - *quiet_since_;
    const base::TimeDelta remaining =
        std::max(min_delay, args_.quiet - elapsed);
    if (remaining <= base::TimeDelta()) {
      quiet_timer_.Stop();
      quiet_at_ = now - started_;
      StartIdle();
      return;
    }
    quiet_timer_.Start(FROM_HERE, remaining,
                       base::BindOnce(&SettleOp::ScheduleQuiet,
                                      weak_factory_.GetWeakPtr(),
                                      base::TimeDelta()));
  }

  void Restart() {
    const bool retried = ResetToQuiet();
    ScheduleQuiet(retried ? kRetryBackoff : base::TimeDelta());
  }

  void StartIdle() {
    if (!args_.idle) {
      idle_ = "skipped";
      return StartFrame();
    }
    phase_ = Phase::kIdle;
    const base::TimeTicks began = base::TimeTicks::Now();
    const std::string frame_token = SettleFrameToken(web_contents());
    if (idle_context_ && !frame_token.empty() &&
        idle_frame_token_ == frame_token) {
      return EvalIdle(attempt_, began, *idle_context_, true);
    }
    if (warming_world_) {
      waiting_warm_world_ = true;
      warm_attempt_ = attempt_;
      idle_began_ = began;
      return;
    }
    RequestFreshWorld(attempt_, began);
  }

  void RequestFreshWorld(int attempt, base::TimeTicks began) {
    const std::string frame_token = SettleFrameToken(web_contents());
    cdp_->Send(
        "Page.createIsolatedWorld", SettleWorldParams(frame_token),
        base::BindOnce(&SettleOp::GotWorld, weak_factory_.GetWeakPtr(),
                       attempt, world_epoch_, frame_token, began),
        {}, kIdleCap);
  }

  void GotWorld(int attempt,
                uint64_t epoch,
                std::string frame_token,
                base::TimeTicks began,
                CdpResult result) {
    if (finished_) {
      return;
    }
    std::optional<int> context =
        result.has_value() ? result->FindInt("executionContextId")
                           : std::nullopt;
    if (context && epoch == world_epoch_) {
      idle_context_ = *context;
      idle_frame_token_ = std::move(frame_token);
    }
    if (attempt != attempt_ || phase_ != Phase::kIdle) {
      return;
    }
    if (!context) {
      idle_ = "unavailable";
      return Restart();
    }
    EvalIdle(attempt, began, *context, false);
  }

  void EvalIdle(int attempt,
                base::TimeTicks began,
                int context,
                bool from_cache) {
    cdp_->Send("Runtime.evaluate", SettleIdleEvalParams(context),
               base::BindOnce(&SettleOp::Idled, weak_factory_.GetWeakPtr(),
                              attempt, began, from_cache),
               {}, kIdleCap);
  }

  void Idled(int attempt,
             base::TimeTicks began,
             bool from_cache,
             CdpResult result) {
    if (attempt != attempt_ || phase_ != Phase::kIdle) {
      return;
    }
    if (from_cache && !result.has_value() && result.error() != "timed out") {
      idle_context_.reset();
      idle_frame_token_.clear();
      return RequestFreshWorld(attempt, began);
    }
    idle_ms_ += (base::TimeTicks::Now() - began).InMilliseconds();
    const base::DictValue* value =
        result.has_value() ? result->FindDict("result") : nullptr;
    const std::optional<bool> timed_out =
        value ? value->FindBool("value") : std::nullopt;
    if (!timed_out.has_value() || *timed_out) {
      idle_ = "timeout";
      return Restart();
    }
    idle_ = "idle";
    StartFrame();
  }

  void StartFrame() {
    if (!args_.frame) {
      frame_ = "skipped";
      return Recheck();
    }
    phase_ = Phase::kFrame;
    frame_began_ = base::TimeTicks::Now();
    frame_timer_.Start(FROM_HERE, kFrameCap,
                       base::BindOnce(&SettleOp::Framed,
                                      weak_factory_.GetWeakPtr(), attempt_,
                                      false));
    web_contents()->GetPrimaryMainFrame()->InsertVisualStateCallback(
        base::BindOnce(&SettleOp::Framed, weak_factory_.GetWeakPtr(),
                       attempt_));
  }

  void Framed(int attempt, bool committed) {
    if (attempt != attempt_ || phase_ != Phase::kFrame) {
      return;
    }
    frame_timer_.Stop();
    frame_ms_ += (base::TimeTicks::Now() - frame_began_).InMilliseconds();
    if (!committed) {
      frame_ = "timeout";
      return Restart();
    }
    frame_ = "committed";
    Recheck();
  }

  bool DrainDropped() {
    const uint64_t dropped = cdp_->TakeDroppedEvents();
    events_dropped_ += dropped;
    network_incomplete_ = network_incomplete_ || dropped > 0;
    return dropped > 0;
  }

  void Recheck() {
    if (DrainDropped() || !Quiet()) {
      return Restart();
    }
    Done(true);
  }

  void TimedOut() {
    ++CliCounts().settles_timed_out;
    Done(false);
  }

  void Done(bool settled) {
    if (finished_) return;
    DrainDropped();
    int long_lived = 0;
    const int inflight = requests_.Count(args_.long_request, &long_lived);
    const int64_t waited = (base::TimeTicks::Now() - started_).InMilliseconds();
    CliCounts().settle_ms += static_cast<uint64_t>(std::max<int64_t>(waited, 0));
    SettleSummary summary;
    summary.settled = settled;
    summary.waited_ms = waited;
    summary.waiting_on = SettleWaitingOn(
        settled, !navigations_.empty() || web_contents()->IsLoading(),
        inflight > args_.max_inflight, phase_ == Phase::kIdle,
        phase_ == Phase::kFrame);
    summary.pending_navigations = static_cast<int>(navigations_.size());
    summary.navigations_seen = navigations_seen_;
    summary.inflight = inflight;
    summary.long_lived = long_lived;
    summary.requests_seen = requests_seen_;
    summary.network_tracked = network_ready_ && !network_incomplete_ &&
                              !requests_.overflowed() && !requests_.SetupPending();
    summary.events_dropped = events_dropped_;
    summary.idle = idle_;
    summary.frame = frame_;
    summary.loops = loops_;
    if (quiet_at_) summary.quiet_at_ms = quiet_at_->InMilliseconds();
    summary.idle_ms = idle_ms_;
    summary.frame_ms = frame_ms_;
    summary.allow_file_pages = args_.allow_file_pages;
    Finish(BuildSettleDict(summary));
  }

  void Fail(const std::string& why) { Finish(base::unexpected(why)); }

  void Finish(base::expected<base::DictValue, std::string> outcome) {
    if (finished_) return;
    finished_ = true;
    deadline_.Stop();
    quiet_timer_.Stop();
    frame_timer_.Stop();
    drawing_.RunAndReset();
    Observe(nullptr);
    if (done_) std::move(done_).Run(std::move(outcome));
    weak_factory_.InvalidateWeakPtrs();
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
  }

  SettleArgs args_;
  SettleDone done_;
  int op_id_ = 0;
  bool finished_ = false;
  bool armed_ = false;
  Phase phase_ = Phase::kQuiet;
  base::TimeTicks started_;
  base::TimeTicks frame_began_;
  std::optional<base::TimeTicks> quiet_since_;
  std::optional<base::TimeDelta> quiet_at_;
  std::set<int64_t> navigations_;
  int navigations_seen_ = 0;
  int attempt_ = 0;
  uint64_t events_dropped_ = 0;
  base::ScopedClosureRunner drawing_;
  std::unique_ptr<CliPolicyWatch> policy_;
  int loops_ = 0;
  SettleRequests requests_;
  int requests_seen_ = 0;
  bool network_ready_ = false;
  bool network_incomplete_ = false;
  std::string idle_ = "pending";
  std::string frame_ = "pending";
  int64_t idle_ms_ = 0;
  int64_t frame_ms_ = 0;
  uint64_t world_epoch_ = 1;
  std::optional<int> idle_context_;
  std::string idle_frame_token_;
  bool warming_world_ = false;
  bool waiting_warm_world_ = false;
  int warm_attempt_ = 0;
  base::TimeTicks idle_began_;
  std::unique_ptr<CdpSession> cdp_;
  base::OneShotTimer deadline_;
  base::OneShotTimer frame_timer_;
  base::OneShotTimer quiet_timer_;
  base::WeakPtrFactory<SettleOp> weak_factory_{this};
};

}

base::ScopedClosureRunner StartSettleOpCallback(content::WebContents* contents,
                                                SettleArgs args,
                                                SettleDone done) {
  return SettleOp::Start(contents, std::move(args), std::move(done));
}

}
