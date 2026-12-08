// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_mojo_snapshot.h"

#include <algorithm>
#include <cstdint>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_reader.h"
#include "chrome/browser/ardia/ac_cli_page_signals.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "third_party/blink/public/mojom/widget/platform_widget.mojom.h"

namespace ardia {
namespace {

constexpr char kTooManyElements[] =
    "the page has more elements than Ardia reads at once";
constexpr base::TimeDelta kMojoSnapshotDeadline = base::Milliseconds(1500);
constexpr size_t kMaxTokenBytes = 128;
constexpr size_t kMaxRoleBytes = 128;
constexpr size_t kMaxTextFieldBytes = 2048;
constexpr size_t kMaxUrlBytes = 4096;
constexpr size_t kEstimatedAxNodeOverhead = 192;

struct MojoBudgetUsage {
  size_t dom = 0;
  size_t ax = 0;
  size_t bytes = 0;
};

std::string BoundedString(const std::string& raw, size_t max_bytes) {
  return raw.size() <= max_bytes ? raw : ClippedUtf8(raw, max_bytes);
}

base::DictValue Prop(std::string name, base::Value value) {
  return base::DictValue()
      .Set("name", std::move(name))
      .Set("value", base::DictValue().Set("value", std::move(value)));
}

base::DictValue AxNodeToDict(const MojoAxNodeData& node) {
  base::DictValue out;
  out.Set("nodeId", base::NumberToString(node.node_id));
  if (node.parent_id != 0) out.Set("parentId", base::NumberToString(node.parent_id));
  if (node.backend_dom_node_id > 0) out.Set("backendDOMNodeId", node.backend_dom_node_id);
  out.Set("ignored", node.ignored);
  out.Set("role", base::DictValue().Set("value", node.role));
  if (!node.name.empty()) out.Set("name", base::DictValue().Set("value", node.name));
  if (!node.value.empty()) out.Set("value", base::DictValue().Set("value", node.value));
  base::ListValue props;
  if (!node.url.empty()) props.Append(Prop("url", base::Value(node.url)));
  if (node.editable) props.Append(Prop("editable", base::Value("plaintext")));
  if (node.disabled) props.Append(Prop("disabled", base::Value(true)));
  if (node.focused) props.Append(Prop("focused", base::Value(true)));
  if (node.modal) props.Append(Prop("modal", base::Value(true)));
  if (node.checked == 0) props.Append(Prop("checked", base::Value("false")));
  else if (node.checked == 1) props.Append(Prop("checked", base::Value("true")));
  else if (node.checked == 2) props.Append(Prop("checked", base::Value("mixed")));
  if (node.expanded == 0) props.Append(Prop("expanded", base::Value(false)));
  else if (node.expanded == 1) props.Append(Prop("expanded", base::Value(true)));
  if (!props.empty()) out.Set("properties", std::move(props));
  if (!node.child_ids.empty()) {
    base::ListValue children;
    for (int32_t child : node.child_ids) {
      children.Append(base::NumberToString(child));
    }
    out.Set("childIds", std::move(children));
  }
  return out;
}

bool ValidateAndConvertSnapshot(const blink::mojom::ArdiaPageSnapshot& snap,
                                const std::set<std::string>& allowed_tokens,
                                size_t rem_dom,
                                size_t rem_ax,
                                size_t rem_bytes,
                                MojoPageData* out,
                                MojoBudgetUsage* used_out,
                                bool* main_over_cap,
                                const std::string& main_token) {
  if (snap.frames.size() > kMaxPageFrames) return false;
  out->viewport = snap.viewport;
  out->viewport_ok = snap.viewport_ok;
  out->frames_truncated = snap.frames_truncated;
  size_t used_dom = 0;
  size_t used_ax = 0;
  size_t used_bytes = 0;
  out->frames.reserve(snap.frames.size());
  for (const auto& frame : snap.frames) {
    if (!frame || frame->frame_token.size() > kMaxTokenBytes ||
        !allowed_tokens.contains(frame->frame_token)) {
      continue;
    }
    const bool is_main = frame->frame_token == main_token;
    if (frame->dom_truncated || frame->dom_nodes.size() > rem_dom - used_dom) {
      if (is_main) { *main_over_cap = true; return false; }
      out->frames_truncated = true;
      continue;
    }
    const size_t ax_room = rem_ax - used_ax;
    if (frame->ax_nodes.size() > ax_room ||
        (frame->ax_truncated && frame->ax_nodes.size() >= ax_room)) {
      if (is_main) { *main_over_cap = true; return false; }
      out->frames_truncated = true;
      continue;
    }
    if (frame->ax_truncated) {
      if (is_main) return false;
      out->frames_truncated = true;
      continue;
    }
    size_t frame_est_bytes = 0;
    bool ax_over = false;
    for (const auto& ax : frame->ax_nodes) {
      if (!ax) continue;
      const size_t avail = rem_bytes - used_bytes - frame_est_bytes;
      const size_t base_est =
          kEstimatedAxNodeOverhead + std::min(ax->role.size(), kMaxRoleBytes) +
          std::min(ax->name.size(), kMaxTextFieldBytes) +
          std::min(ax->value.size(), kMaxTextFieldBytes) +
          std::min(ax->url.size(), kMaxUrlBytes);
      if (base_est > avail || ax->child_ids.size() > (avail - base_est) / 24) {
        ax_over = true;
        break;
      }
      frame_est_bytes += base_est + ax->child_ids.size() * 24;
    }
    if (ax_over) {
      if (is_main) { *main_over_cap = true; return false; }
      out->frames_truncated = true;
      continue;
    }
    used_dom += frame->dom_nodes.size();
    used_ax += frame->ax_nodes.size();
    used_bytes += frame_est_bytes;
    MojoFrameData dst;
    dst.frame_token = frame->frame_token;
    dst.parent_frame_token =
        BoundedString(frame->parent_frame_token, kMaxTokenBytes);
    dst.owner_dom_node_id = frame->owner_dom_node_id;
    dst.document_url = BoundedString(frame->document_url, kMaxUrlBytes);
    dst.frame_size = frame->frame_size;
    dst.scroll_offset = frame->scroll_offset;
    dst.classified = frame->classified;
    dst.dom_truncated = frame->dom_truncated;
    dst.ax_truncated = frame->ax_truncated;
    dst.dom_nodes.reserve(frame->dom_nodes.size());
    for (const auto& dom : frame->dom_nodes) {
      if (!dom) continue;
      dst.dom_nodes.push_back(
          {dom->backend_node_id, dom->has_bounds, dom->bounds,
           dom->has_client_rect, dom->client_rect, dom->clickable,
           dom->sensitive,
           BoundedString(dom->child_frame_token, kMaxTokenBytes)});
    }
    dst.ax_nodes.reserve(frame->ax_nodes.size());
    for (const auto& ax : frame->ax_nodes) {
      if (!ax) continue;
      dst.ax_nodes.push_back(
          {ax->node_id, ax->parent_id, ax->backend_dom_node_id, ax->ignored,
           BoundedString(ax->role, kMaxRoleBytes),
           BoundedString(ax->name, kMaxTextFieldBytes),
           BoundedString(ax->value, kMaxTextFieldBytes),
           BoundedString(ax->url, kMaxUrlBytes), ax->editable, ax->disabled,
           ax->focused, ax->modal, ax->checked, ax->expanded, ax->child_ids});
    }
    out->frames.push_back(std::move(dst));
  }
  if (used_out) {
    used_out->dom = used_dom;
    used_out->ax = used_ax;
    used_out->bytes = used_bytes;
  }
  return true;
}

class MojoSnapshotRunner : public content::WebContentsObserver {
 public:
  MojoSnapshotRunner(content::WebContents* contents,
                     std::vector<MojoPlannedFrame> planned,
                     std::set<std::string> planned_tokens,
                     double scale,
                     MojoSnapshotDone done)
      : content::WebContentsObserver(contents),
        contents_(contents),
        planned_(std::move(planned)),
        planned_tokens_(std::move(planned_tokens)),
        scale_(scale),
        done_(std::move(done)) {
    state_.frames.resize(planned_.size());
    for (size_t i = 0; i < planned_.size(); ++i) {
      state_.frames[i].token = planned_[i].token;
      state_.frames[i].parent = planned_[i].parent;
    }
  }

  ~MojoSnapshotRunner() override = default;

  base::WeakPtr<MojoSnapshotRunner> GetWeakPtr() {
    return weak_factory_.GetWeakPtr();
  }

  void CompleteFallback() {
    MojoSnapshotOutcome outcome;
    outcome.status = MojoSnapshotOutcome::Status::kFallback;
    Complete(std::move(outcome));
  }

  void CompleteError(std::string error, bool permanent = false) {
    MojoSnapshotOutcome outcome;
    outcome.status = MojoSnapshotOutcome::Status::kError;
    outcome.error = std::move(error);
    outcome.failed_permanently = permanent;
    Complete(std::move(outcome));
  }

  void CompleteOversized(std::string error) {
    MojoSnapshotOutcome outcome;
    outcome.status = MojoSnapshotOutcome::Status::kOversized;
    outcome.error = std::move(error);
    Complete(std::move(outcome));
  }

  void Start() {
    if (!contents_ || contents_->IsBeingDestroyed() || planned_.empty())
      return CompleteFallback();
    std::vector<std::string> root_tokens;
    for (const MojoPlannedFrame& p : planned_) {
      if (!allowed_by_root_.contains(p.local_root)) root_tokens.push_back(p.local_root);
      allowed_by_root_[p.local_root].insert(p.token);
    }
    std::vector<std::pair<std::string, content::RenderWidgetHost*>> targets;
    for (const std::string& token : root_tokens) {
      content::RenderFrameHost* frame = FrameWithToken(contents_, token);
      if (!frame || !frame->IsRenderFrameLive() || CliFrameRefused(frame)) {
        if (token == planned_[0].token) return CompleteFallback();
        state_.truncated = true;
        continue;
      }
      content::RenderWidgetHost* rwh = frame->GetRenderWidgetHost();
      if (!rwh) return CompleteFallback();
      targets.emplace_back(token, rwh);
    }
    if (targets.empty()) return CompleteFallback();
    content::RenderFrameHost* main = contents_->GetPrimaryMainFrame();
    const int32_t main_script_id =
        main ? GetDocumentPageScriptId(main).value_or(-1) : -1;
    pending_ = static_cast<int>(targets.size());
    root_order_ = root_tokens;
    deadline_.Start(
        FROM_HERE, kMojoSnapshotDeadline,
        base::BindOnce(&MojoSnapshotRunner::OnDeadline,
                       weak_factory_.GetWeakPtr()));
    base::WeakPtr<MojoSnapshotRunner> self = weak_factory_.GetWeakPtr();
    for (const auto& [token, rwh] : targets) {
      const bool is_main = token == planned_[0].token;
      const auto& allowed = allowed_by_root_[token];
      std::vector<std::string> allowed_vec(allowed.begin(), allowed.end());
      rwh->CaptureArdiaPageSnapshot(
          is_main ? main_script_id : -1, static_cast<uint32_t>(kMaxPageFrames),
          static_cast<uint32_t>(kMaxRetainedDomNodes),
          static_cast<uint32_t>(kMaxRetainedAxNodes), allowed_vec,
          base::BindOnce(&MojoSnapshotRunner::OnSnapshot, self, token));
      if (!self) return;
    }
  }

  void Cancel() {
    if (finished_) return;
    finished_ = true;
    deadline_.Stop();
    done_.Reset();
    pending_children_.clear();
    weak_factory_.InvalidateWeakPtrs();
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
  }

  void DidFinishNavigation(content::NavigationHandle* navigation) override {
    if (!navigation->HasCommitted() || navigation->IsSameDocument()) return;
    if (content::RenderFrameHost* frame = navigation->GetRenderFrameHost()) {
      stale_tokens_.insert(frame->GetDevToolsFrameToken().ToString());
    }
  }

  void WebContentsDestroyed() override { CompleteError("the tab closed"); }

 private:
  void OnDeadline() {
    if (finished_) return;
    if (main_replied_) {
      state_.truncated = true;
      return Finish();
    }
    CompleteFallback();
  }

  void FlushPendingChildren() {
    for (const std::string& token : root_order_) {
      auto it = pending_children_.find(token);
      if (it == pending_children_.end()) continue;
      IngestMojoPageData(it->second, planned_, allowed_by_root_[token], false,
                         &state_);
    }
    pending_children_.clear();
    pending_child_usage_ = {};
  }

  void OnSnapshot(std::string root_token,
                  blink::mojom::ArdiaPageSnapshotPtr snap) {
    if (finished_) return;
    --pending_;
    const std::string& main_token = planned_[0].token;
    const bool is_main = root_token == main_token;
    if (!snap) {
      if (is_main) return CompleteFallback();
      state_.truncated = true;
    } else {
      const auto& allowed = allowed_by_root_[root_token];
      MojoPageData data;
      MojoBudgetUsage used;
      bool main_over_cap = false;
      const size_t rem_dom =
          is_main
              ? kMaxRetainedDomNodes
              : (main_replied_ ? kMaxRetainedDomNodes - state_.retained_dom_nodes
                               : kMaxRetainedDomNodes - pending_child_usage_.dom);
      const size_t rem_ax =
          is_main
              ? kMaxRetainedAxNodes
              : (main_replied_ ? kMaxRetainedAxNodes - state_.retained_ax_nodes
                               : kMaxRetainedAxNodes - pending_child_usage_.ax);
      const size_t rem_bytes =
          is_main
              ? kMaxRetainedAxBytes
              : (main_replied_
                     ? kMaxRetainedAxBytes - state_.retained_ax_bytes
                     : kMaxRetainedAxBytes - pending_child_usage_.bytes);
      const bool ok = ValidateAndConvertSnapshot(*snap, allowed, rem_dom, rem_ax,
                                                 rem_bytes, &data, &used,
                                                 &main_over_cap, main_token);
      snap.reset();
      if (!ok) {
        if (main_over_cap) return CompleteOversized(kTooManyElements);
        if (is_main) return CompleteFallback();
        state_.truncated = true;
      } else if (is_main) {
        main_replied_ = true;
        IngestMojoPageData(data, planned_, allowed, true, &state_);
        if (state_.main_oversized) return CompleteOversized(state_.oversize_error);
        if (state_.main_fallback) return CompleteFallback();
        FlushPendingChildren();
      } else if (main_replied_) {
        IngestMojoPageData(data, planned_, allowed, false, &state_);
      } else {
        pending_child_usage_.dom += used.dom;
        pending_child_usage_.ax += used.ax;
        pending_child_usage_.bytes += used.bytes;
        pending_children_[root_token] = std::move(data);
      }
    }
    if (pending_ == 0) {
      Finish();
    }
  }

  void Finish() {
    deadline_.Stop();
    pending_children_.clear();
    if (!state_.viewport_ok || state_.frames.empty() ||
        state_.frames[0].ax_nodes.empty()) {
      return CompleteFallback();
    }
    bool documents_changed = false;
    for (size_t i = 0; i < planned_.size(); ++i) {
      if (stale_tokens_.contains(planned_[i].token)) {
        if (i == 0) {
          return CompleteError("the page navigated while Ardia read it");
        }
        state_.frames[i].ax_nodes.clear();
        state_.truncated = true;
        documents_changed = true;
      }
      content::RenderFrameHost* live =
          FrameWithToken(contents_, planned_[i].token);
      documents_changed = documents_changed || !live;
      if (!live || CliFrameRefused(live)) {
        if (i == 0) {
          return CompleteError("this page can't be read", live != nullptr);
        }
        state_.frames[i].ax_nodes.clear();
        state_.truncated = true;
      }
    }
    std::string error;
    std::optional<PageModel> model = BuildPageModel(
        state_.frames, state_.docs, scale_, state_.viewport, &error);
    if (!model) {
      return CompleteFallback();
    }
    for (size_t i = 0; i < planned_.size() && i < model->frames.size(); ++i) {
      model->frames[i].local_root = planned_[i].local_root;
      model->frames[i].session = planned_[i].session;
      model->frames[i].reachable = planned_[i].reachable;
    }
    model->frames_truncated = model->frames_truncated || state_.truncated;
    model->documents_changed = documents_changed;
    model->main_frame_id = planned_[0].token;
    if (content::RenderFrameHost* main = contents_->GetPrimaryMainFrame()) {
      model->main_nav_seq = GetDocumentNavSeq(main);
    }
    MojoSnapshotOutcome ok;
    ok.status = MojoSnapshotOutcome::Status::kOk;
    ok.model = std::move(model);
    Complete(std::move(ok));
  }

  void Complete(MojoSnapshotOutcome outcome) {
    if (finished_) return;
    finished_ = true;
    deadline_.Stop();
    pending_children_.clear();
    weak_factory_.InvalidateWeakPtrs();
    MojoSnapshotDone done = std::move(done_);
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
    if (done) {
      std::move(done).Run(std::move(outcome));
    }
  }

  raw_ptr<content::WebContents> contents_;
  std::vector<MojoPlannedFrame> planned_;
  std::set<std::string> planned_tokens_;
  std::map<std::string, std::set<std::string>> allowed_by_root_;
  std::vector<std::string> root_order_;
  std::map<std::string, MojoPageData> pending_children_;
  MojoBudgetUsage pending_child_usage_;
  bool main_replied_ = false;
  double scale_;
  MojoSnapshotDone done_;
  MojoIngestState state_;
  std::set<std::string> stale_tokens_;
  base::OneShotTimer deadline_;
  int pending_ = 0;
  bool finished_ = false;
  base::WeakPtrFactory<MojoSnapshotRunner> weak_factory_{this};
};

}

void IngestMojoPageData(const MojoPageData& page,
                        const std::vector<MojoPlannedFrame>& planned,
                        const std::set<std::string>& allowed_tokens,
                        bool is_main_widget,
                        MojoIngestState* state) {
  if (is_main_widget && page.viewport_ok) {
    state->viewport = page.viewport;
    state->viewport_ok = true;
  }
  state->truncated = state->truncated || page.frames_truncated;
  std::map<std::string, size_t> index_by_token;
  for (size_t i = 0; i < planned.size(); ++i) {
    index_by_token[planned[i].token] = i;
  }
  for (const MojoFrameData& frame : page.frames) {
    if (!allowed_tokens.contains(frame.frame_token) ||
        !state->seen_frames.insert(frame.frame_token).second) {
      continue;
    }
    auto idx_it = index_by_token.find(frame.frame_token);
    if (idx_it == index_by_token.end()) continue;
    const size_t frame_index = idx_it->second;
    const bool is_main = frame_index == 0;
    if (frame.dom_truncated ||
        frame.dom_nodes.size() >
            kMaxRetainedDomNodes - state->retained_dom_nodes) {
      if (is_main) {
        state->main_oversized = true;
        state->oversize_error = kTooManyElements;
        return;
      }
      state->truncated = true;
      continue;
    }
    state->retained_dom_nodes += frame.dom_nodes.size();
    DocRead doc;
    doc.url = frame.document_url;
    doc.frame_size = frame.frame_size;
    doc.scroll = frame.scroll_offset;
    for (const MojoDomNodeData& node : frame.dom_nodes) {
      const int id = node.backend_node_id;
      if (id > 0) doc.known.insert(id);
      if (node.clickable && id > 0) doc.clickable.insert(id);
      if (node.sensitive && id > 0) doc.sensitive.insert(id);
      if (node.has_bounds && id > 0) {
        auto [it, added] = doc.rects.emplace(id, node.bounds);
        if (!added) it->second.Union(node.bounds);
      }
      if (node.has_client_rect && id > 0) {
        doc.client.emplace(id, node.client_rect);
      }
      if (!node.child_frame_token.empty() && id > 0) {
        auto child_it = index_by_token.find(node.child_frame_token);
        if (child_it != index_by_token.end() && child_it->second > 0 &&
            planned[child_it->second].parent == static_cast<int>(frame_index) &&
            state->frames[child_it->second].owner_dom == 0) {
          state->frames[child_it->second].owner_dom = id;
        }
      }
    }
    doc.classified =
        frame.classified && !doc.url.empty() && !doc.rects.empty();
    state->docs[frame.frame_token] = std::move(doc);
    if (frame_index > 0 && frame.owner_dom_node_id > 0 &&
        planned[frame_index].parent >= 0 &&
        allowed_tokens.contains(planned[planned[frame_index].parent].token) &&
        state->frames[frame_index].owner_dom == 0) {
      state->frames[frame_index].owner_dom = frame.owner_dom_node_id;
    }
    const size_t ax_room = kMaxRetainedAxNodes - state->retained_ax_nodes;
    if (frame.ax_nodes.size() > ax_room ||
        (frame.ax_truncated && frame.ax_nodes.size() >= ax_room)) {
      if (is_main) {
        state->main_oversized = true;
        state->oversize_error =
            std::string("the page's accessibility tree couldn't be read: ") +
            kTooManyElements;
        return;
      }
      state->truncated = true;
      continue;
    }
    if (frame.ax_truncated) {
      if (is_main) {
        state->main_fallback = true;
        return;
      }
      state->truncated = true;
      continue;
    }
    base::ListValue ax_list;
    for (const MojoAxNodeData& ax : frame.ax_nodes) {
      ax_list.Append(AxNodeToDict(ax));
    }
    const std::optional<size_t> bytes = RetainedBytesWithin(
        ax_list, kMaxRetainedAxBytes - state->retained_ax_bytes);
    if (!bytes) {
      if (is_main) {
        state->main_oversized = true;
        state->oversize_error =
            std::string("the page's accessibility tree couldn't be read: ") +
            kTooManyElements;
        return;
      }
      state->truncated = true;
      continue;
    }
    state->retained_ax_nodes += ax_list.size();
    state->retained_ax_bytes += *bytes;
    state->frames[frame_index].ax_nodes = std::move(ax_list);
  }
}

base::ScopedClosureRunner StartMojoPageSnapshot(
    content::WebContents* contents,
    std::vector<MojoPlannedFrame> planned,
    std::set<std::string> planned_tokens,
    double scale,
    MojoSnapshotDone done) {
  auto* runner = new MojoSnapshotRunner(
      contents, std::move(planned), std::move(planned_tokens), scale,
      std::move(done));
  base::ScopedClosureRunner cancel(
      base::BindOnce(&MojoSnapshotRunner::Cancel, runner->GetWeakPtr()));
  runner->Start();
  return cancel;
}

}
