// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_mojo_hit_probe.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/weak_ptr.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "chrome/browser/ardia/ac_cli_hit_probe_internal.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "third_party/blink/public/mojom/widget/platform_widget.mojom.h"

namespace ardia {
namespace {

constexpr base::TimeDelta kMojoHitDeadline = base::Milliseconds(800);
constexpr int kMaxMojoHitProbesInFlight = 4;
constexpr size_t kMaxHitAncestors = 32;
constexpr size_t kMaxHitClickTypes = 16;
constexpr size_t kMaxHitTokenBytes = 128;
constexpr size_t kMaxHitErrorBytes = 512;

std::string ClipHitField(const std::string& s, size_t max_bytes) {
  return s.size() <= max_bytes ? s : cli_hit_probe_internal::Clipped(s, max_bytes);
}

bool ValidateAndConvertHitProbe(
    const blink::mojom::ArdiaHitProbeResult& result,
    MojoHitProbeData* out) {
  if (result.ancestors.size() > kMaxHitAncestors ||
      result.hit_frame_id.size() > kMaxHitTokenBytes ||
      result.owned_frame_id.size() > kMaxHitTokenBytes ||
      result.hit_backend_node_id < 0) {
    return false;
  }
  out->ok = result.ok;
  out->error = ClipHitField(result.error, kMaxHitErrorBytes);
  out->hit_backend_node_id = result.hit_backend_node_id;
  out->hit_frame_id = ClipHitField(result.hit_frame_id, kMaxHitTokenBytes);
  out->hit_node_name = ClipHitField(result.hit_node_name, 64);
  out->owned_frame_id = ClipHitField(result.owned_frame_id, kMaxHitTokenBytes);
  out->has_target_result = result.has_target_result;
  out->occluded = result.occluded;
  out->target_found = result.target_found;
  out->ancestors.reserve(result.ancestors.size());
  for (const auto& ancestor : result.ancestors) {
    if (!ancestor) continue;
    if (ancestor->click_types.size() > kMaxHitClickTypes) {
      return false;
    }
    std::vector<std::string> types;
    types.reserve(ancestor->click_types.size());
    for (const std::string& t : ancestor->click_types) {
      if (t.size() <= 32) {
        types.push_back(t);
      }
    }
    out->ancestors.push_back(
        {ancestor->backend_node_id, ClipHitField(ancestor->node_name, 64),
         std::move(types)});
  }
  return true;
}

class MojoHitProbeRunner : public content::WebContentsObserver {
 public:
  MojoHitProbeRunner(content::WebContents* contents,
                     double x,
                     double y,
                     std::optional<int> target,
                     PageSignalReply reply,
                     base::OnceClosure fallback)
      : content::WebContentsObserver(contents),
        x_(x),
        y_(y),
        target_(target),
        reply_(std::move(reply)),
        fallback_(std::move(fallback)) {
    ++cli_hit_probe_internal::ProbeCounts().in_flight;
  }

  ~MojoHitProbeRunner() override { ReleaseSlot(); }

  base::WeakPtr<MojoHitProbeRunner> GetWeakPtr() {
    return weak_factory_.GetWeakPtr();
  }

  void Start() {
    content::WebContents* contents = web_contents();
    if (!contents || contents->IsBeingDestroyed()) {
      return End(base::unexpected("ardia: the tab closed"));
    }
    content::RenderFrameHost* main = contents->GetPrimaryMainFrame();
    content::RenderWidgetHost* rwh = main ? main->GetRenderWidgetHost() : nullptr;
    if (!main || !rwh) {
      return TriggerFallback();
    }
    ++cli_hit_probe_internal::ProbeCounts().hit_tests;
    const int32_t excluded_script_id =
        GetDocumentPageScriptId(main).value_or(-1);
    deadline_.Start(
        FROM_HERE, kMojoHitDeadline,
        base::BindOnce(&MojoHitProbeRunner::TriggerFallback,
                       weak_factory_.GetWeakPtr()));
    rwh->RunArdiaHitProbe(
        x_, y_, target_.value_or(0), target_.has_value(), excluded_script_id,
        base::BindOnce(&MojoHitProbeRunner::OnResult,
                       weak_factory_.GetWeakPtr()));
  }

  void Cancel() {
    if (done_) {
      return;
    }
    ++cli_hit_probe_internal::ProbeCounts().cancelled;
    done_ = true;
    deadline_.Stop();
    reply_.Reset();
    fallback_.Reset();
    ReleaseSlot();
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
  }

  void WebContentsDestroyed() override { Fail("ardia: the tab closed"); }

  void DidFinishNavigation(content::NavigationHandle* navigation) override {
    if (!navigation->HasCommitted() || navigation->IsSameDocument()) {
      return;
    }
    if (navigation->IsInPrimaryMainFrame()) {
      Fail("ardia: the page navigated during the hit test");
    }
  }

 private:
  void ReleaseSlot() {
    if (slot_held_) {
      slot_held_ = false;
      --cli_hit_probe_internal::ProbeCounts().in_flight;
    }
  }

  void OnResult(blink::mojom::ArdiaHitProbeResultPtr result) {
    if (done_) {
      return;
    }
    if (!result) {
      return TriggerFallback();
    }
    MojoHitProbeData data;
    const bool valid = ValidateAndConvertHitProbe(*result, &data);
    result.reset();
    if (!valid) {
      return TriggerFallback();
    }
    if (!data.ok) {
      if (target_ &&
          data.error == "ardia: there's no node with that backendNodeId") {
        return TriggerFallback();
      }
      return Fail(data.error.empty()
                      ? std::string("ardia: nothing is drawn at that point")
                      : data.error);
    }
    content::WebContents* contents = web_contents();
    content::RenderFrameHost* frame =
        cli_hit_probe_internal::FrameWithId(contents, data.hit_frame_id);
    const bool inspectable =
        frame && cli_hit_probe_internal::FrameInspectable(frame);
    if (!inspectable) {
      return Fail("ardia: DevTools can't inspect the frame at that point");
    }
    if (target_ && *target_ != data.hit_backend_node_id &&
        !cli_hit_probe_internal::ReachableFramesInspectable(contents)) {
      return Fail(
          "ardia: DevTools can't inspect every frame that node may be in");
    }
    content::RenderFrameHost* owned =
        !data.owned_frame_id.empty()
            ? cli_hit_probe_internal::FrameWithId(contents, data.owned_frame_id)
            : nullptr;
    const bool remote = owned && owned->IsCrossProcessSubframe();
    auto built =
        BuildHitProbeDictFromMojo(data, target_, inspectable, remote);
    if (!built.has_value()) {
      return Fail(built.error());
    }
    End(std::move(built));
  }

  void TriggerFallback() {
    if (done_) {
      return;
    }
    done_ = true;
    deadline_.Stop();
    ReleaseSlot();
    base::OnceClosure fb = std::move(fallback_);
    reply_.Reset();
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
    if (fb) {
      std::move(fb).Run();
    }
  }

  void Fail(std::string error) {
    if (done_) {
      return;
    }
    ++cli_hit_probe_internal::ProbeCounts().hit_tests_failed;
    End(base::unexpected(std::move(error)));
  }

  void End(base::expected<base::DictValue, std::string> outcome) {
    done_ = true;
    deadline_.Stop();
    ReleaseSlot();
    fallback_.Reset();
    PageSignalReply reply = std::move(reply_);
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
    if (reply) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(std::move(reply), std::move(outcome)));
    }
  }

  double x_;
  double y_;
  std::optional<int> target_;
  PageSignalReply reply_;
  base::OnceClosure fallback_;
  bool done_ = false;
  bool slot_held_ = true;
  base::OneShotTimer deadline_;
  base::WeakPtrFactory<MojoHitProbeRunner> weak_factory_{this};
};

}

base::expected<base::DictValue, std::string> BuildHitProbeDictFromMojo(
    const MojoHitProbeData& data,
    std::optional<int> target,
    bool hit_frame_inspectable,
    bool owned_frame_is_cross_process) {
  if (!data.ok) {
    return base::unexpected(
        data.error.empty() ? std::string("ardia: nothing is drawn at that point")
                           : data.error);
  }
  if (!hit_frame_inspectable) {
    return base::unexpected(
        "ardia: DevTools can't inspect the frame at that point");
  }
  base::DictValue out;
  out.Set("hit", base::DictValue()
                     .Set("backendNodeId", data.hit_backend_node_id)
                     .Set("frameId", data.hit_frame_id));
  if (owned_frame_is_cross_process && !data.owned_frame_id.empty()) {
    cli_hit_probe_internal::MarkRemoteFrame(
        out, data.owned_frame_id, target && *target == data.hit_backend_node_id);
    return out;
  }
  if (target) {
    if (*target == data.hit_backend_node_id) {
      out.Set("occluded", false);
    } else if (data.has_target_result) {
      cli_hit_probe_internal::MarkHitOccluded(out, data.occluded,
                                              data.target_found);
    }
  }
  if (!data.hit_node_name.empty()) {
    cli_hit_probe_internal::SetHitNodeName(
        out, cli_hit_probe_internal::Clipped(data.hit_node_name, 64));
  }
  std::vector<cli_hit_probe_internal::AncestorInfo> info;
  info.reserve(data.ancestors.size());
  for (const MojoHitAncestorData& src : data.ancestors) {
    cli_hit_probe_internal::AncestorInfo item;
    item.backend = src.backend_node_id;
    item.name = cli_hit_probe_internal::Clipped(src.node_name, 64);
    for (const std::string& type : src.click_types) {
      if (cli_hit_probe_internal::IsClickType(type) &&
          !item.click_types.contains(type)) {
        item.click_types.Append(type);
      }
    }
    item.finalized = true;
    info.push_back(std::move(item));
  }
  size_t prefix_checked = 0;
  size_t depth = 0;
  std::string error;
  const cli_hit_probe_internal::PrefixOutcome step =
      cli_hit_probe_internal::AdvanceAncestorPrefix(info, prefix_checked, depth,
                                                    out, error);
  if (step == cli_hit_probe_internal::PrefixOutcome::kFailed) {
    return base::unexpected(std::move(error));
  }
  cli_hit_probe_internal::FinalizeHitProbeDict(out, depth, info.size());
  return out;
}

base::ScopedClosureRunner StartMojoHitProbe(content::WebContents* contents,
                                            double x,
                                            double y,
                                            std::optional<int> target,
                                            PageSignalReply reply,
                                            base::OnceClosure fallback) {
  if (cli_hit_probe_internal::ProbeCounts().in_flight >=
      kMaxMojoHitProbesInFlight) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(
            std::move(reply),
            base::unexpected(
                std::string("ardia: too many hit tests are running"))));
    return base::ScopedClosureRunner();
  }
  auto* runner = new MojoHitProbeRunner(contents, x, y, target,
                                        std::move(reply), std::move(fallback));
  base::ScopedClosureRunner cancel(
      base::BindOnce(&MojoHitProbeRunner::Cancel, runner->GetWeakPtr()));
  runner->Start();
  return cancel;
}

base::ScopedClosureRunner StartHitProbeWithMojoFallback(
    content::WebContents* contents,
    double x,
    double y,
    std::optional<int> target,
    PageSignalReply reply,
    base::OnceCallback<base::ScopedClosureRunner(content::WebContents*,
                                                 double,
                                                 double,
                                                 std::optional<int>,
                                                 PageSignalReply)> start_cdp) {
  struct CancelState {
    bool cancelled = false;
    bool fell_back = false;
    base::ScopedClosureRunner active;
  };
  auto state = std::make_shared<CancelState>();
  auto [reply_mojo, reply_cdp] = base::SplitOnceCallback(std::move(reply));
  base::WeakPtr<content::WebContents> weak_contents =
      contents ? contents->GetWeakPtr() : base::WeakPtr<content::WebContents>();
  base::ScopedClosureRunner mojo_cancel = StartMojoHitProbe(
      contents, x, y, target, std::move(reply_mojo),
      base::BindOnce(
          [](std::shared_ptr<CancelState> st,
             base::WeakPtr<content::WebContents> wc,
             double px,
             double py,
             std::optional<int> pt,
             PageSignalReply cb,
             base::OnceCallback<base::ScopedClosureRunner(
                 content::WebContents*,
                 double,
                 double,
                 std::optional<int>,
                 PageSignalReply)> cdp) {
            st->fell_back = true;
            if (st->cancelled) {
              return;
            }
            if (!wc || wc->IsBeingDestroyed()) {
              base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                  FROM_HERE,
                  base::BindOnce(std::move(cb),
                                 base::unexpected("ardia: the tab closed")));
              return;
            }
            st->active.ReplaceClosure(base::OnceClosure());
            st->active =
                std::move(cdp).Run(wc.get(), px, py, pt, std::move(cb));
          },
          state, weak_contents, x, y, target, std::move(reply_cdp),
          std::move(start_cdp)));
  if (!state->fell_back && !state->cancelled) {
    state->active = std::move(mojo_cancel);
  } else {
    mojo_cancel.ReplaceClosure(base::OnceClosure());
  }
  return base::ScopedClosureRunner(base::BindOnce(
      [](std::shared_ptr<CancelState> st) {
        st->cancelled = true;
        st->active.RunAndReset();
      },
      state));
}

}
