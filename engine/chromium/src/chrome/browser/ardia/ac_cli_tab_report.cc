// Copyright 2026 Ardia. Apache-2.0.

#include <cmath>
#include <cstdint>
#include <limits>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/json/json_writer.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"

namespace ardia {
namespace {

constexpr size_t kDismissChoices = 4;

}

std::vector<int> OcclusionCandidates(const PageModel& model,
                                     int scope,
                                     size_t limit) {
  std::vector<int> found;
  for (size_t i = 0; i < model.items.size() && found.size() < limit; ++i) {
    const int index = static_cast<int>(i);
    const AxItem& item = model.items[i];
    if (item.interactive && !item.hidden && model.InViewport(index) &&
        model.IsAncestor(scope, index)) {
      found.push_back(index);
    }
  }
  return found;
}

content::RenderFrameHost* FrameWithToken(content::WebContents* contents,
                                         const std::string& token) {
  content::RenderFrameHost* found = nullptr;
  contents->GetPrimaryMainFrame()->ForEachRenderFrameHost(
      [&](content::RenderFrameHost* frame) {
        if (!found && frame->GetDevToolsFrameToken().ToString() == token) {
          found = frame;
        }
      });
  return found;
}

bool HitFrameRefused(content::WebContents* contents,
                     const PageModel& model,
                     int hit) {
  if (hit < 0) {
    return CliAnyFrameRefused(contents);
  }
  content::RenderFrameHost* frame =
      FrameWithToken(contents, model.frames[model.items[hit].frame].token);
  return !frame || CliFrameRefused(frame);
}

bool ModelFramesRefused(content::WebContents* contents, const PageModel& model) {
  for (size_t f = 0; f < model.frames.size(); ++f) {
    if (f > 0 && model.frames[f].host < 0) {
      continue;
    }
    content::RenderFrameHost* frame = FrameWithToken(contents, model.frames[f].token);
    if (frame && CliFrameRefused(frame)) {
      return true;
    }
  }
  return false;
}

base::DictValue DescribeClick(const PageModel& model,
                              RefStore* refs,
                              gfx::PointF point,
                              int hit,
                              int target) {
  base::DictValue out;
  out.Set("point", base::ListValue()
                       .Append(std::round(point.x() * 10) / 10)
                       .Append(std::round(point.y() * 10) / 10));
  out.Set("verified", hit >= 0);
  if (hit >= 0) {
    out.Set("hit", DescribeItem(model, refs, hit));
  }
  if (target >= 0) {
    out.Set("target", DescribeItem(model, refs, target));
  }
  ReportBlocker(model, refs, hit, target, &out);
  return out;
}

base::DictValue DescribeItem(const PageModel& model, RefStore* refs, int item) {
  const AxItem& data = model.items[item];
  base::DictValue out;
  out.Set("ref", refs->RefFor(model, item));
  out.Set("role", data.role);
  out.Set("name", data.name);
  out.Set("box", BoxValue(data.box));
  if (data.frame > 0) {
    out.Set("frame", data.frame);
  }
  return out;
}

int ReportBlocker(const PageModel& model,
                  RefStore* refs,
                  int hit,
                  int target,
                  base::DictValue* out) {
  int blocker = -1;
  if (target >= 0) {
    blocker = BlockerOf(model, hit, target);
  } else if (hit >= 0 && model.modal >= 0 && !model.IsAncestor(model.modal, hit)) {
    blocker = model.modal;
  }
  out->Set("blocked", blocker >= 0);
  if (blocker < 0) {
    return blocker;
  }
  out->Set("blocker", DescribeItem(model, refs, blocker));
  std::vector<DismissChoice> choices =
      DismissChoices(model, blocker, kDismissChoices);
  if (choices.empty() && model.modal >= 0 && blocker != model.modal &&
      model.IsAncestor(model.modal, hit)) {
    choices = DismissChoices(model, model.modal, kDismissChoices);
  }
  base::ListValue listed;
  for (const DismissChoice& choice : choices) {
    base::DictValue described = DescribeItem(model, refs, choice.item);
    described.Set("kind", choice.kind);
    listed.Append(std::move(described));
  }
  if (!choices.empty()) {
    ++CliCounts().dismiss_found;
    out->Set("dismiss", listed.front().Clone());
  }
  out->Set("choices", std::move(listed));
  return blocker;
}

base::DictValue RenderSnapshot(const PageModel& model,
                               RefStore* refs,
                               const std::map<int, int>& occluded_by,
                               const SnapshotRender& render) {
  const int scope = render.scope;
  base::ListValue listed;
  std::set<int> blockers;
  for (const auto& [item, blocker] : occluded_by) {
    blockers.insert(blocker);
  }
  size_t bytes = 0;
  bool truncated = model.items_truncated;
  int interactive = 0;
  const int base_depth = model.items[scope].depth;
  for (size_t i = 0; i < model.items.size(); ++i) {
    const int index = static_cast<int>(i);
    const AxItem& item = model.items[i];
    if (item.hidden || !model.IsAncestor(scope, index)) {
      continue;
    }
    if (item.interactive) {
      ++interactive;
    }
    const bool blocker = blockers.contains(index);
    bool include = item.interactive || blocker;
    if (!include && !render.interactive_only) {
      include = item.structural || item.frame_host ||
                (item.text && !(item.parent >= 0 &&
                                (model.items[item.parent].interactive ||
                                 model.items[item.parent].role ==
                                     "heading") &&
                                model.items[item.parent].name == item.name));
    }
    if (!include) {
      continue;
    }
    if (listed.size() >= render.max_refs || bytes >= render.max_text) {
      truncated = true;
      break;
    }
    base::DictValue row;
    row.Set("ref", refs->RefFor(model, index));
    row.Set("role", item.text ? std::string("text") : item.role);
    if (!item.name.empty()) {
      row.Set("name", item.name);
    }
    if (!item.value.empty() && item.value != item.name) {
      row.Set("value", item.value);
    }
    if (item.redacted) {
      row.Set("redacted", true);
    }
    row.Set("box", BoxValue(item.box));
    row.Set("bounds", BoundsValue(item.box));
    row.Set("depth", item.depth - base_depth);
    if (item.frame > 0) {
      row.Set("frame", item.frame);
      if (static_cast<size_t>(item.frame) < model.frames.size() &&
          !model.frames[item.frame].token.empty()) {
        row.Set("frameToken", model.frames[item.frame].token);
      }
    }
    if (item.disabled) {
      row.Set("disabled", true);
    }
    if (item.checked >= 0) {
      if (item.checked == 2) {
        row.Set("checked", "mixed");
      } else {
        row.Set("checked", item.checked == 1);
      }
    }
    if (item.expanded >= 0) {
      row.Set("expanded", item.expanded == 1);
    }
    if (item.focused) {
      row.Set("focused", true);
    }
    if (!model.InViewport(index)) {
      row.Set("offscreen", true);
    }
    if (item.interactive) {
      row.Set("fp", Fingerprint(item));
      if (item.dom > 0) {
        row.Set("node", item.dom);
      }
    }
    auto occluded = occluded_by.find(index);
    if (occluded != occluded_by.end()) {
      row.Set("occludedBy", refs->RefFor(model, occluded->second));
    }
    if (blocker) {
      row.Set("blocker", true);
    }
    bytes += item.name.size() + item.value.size() + 48;
    listed.Append(std::move(row));
  }
  CliCounts().snapshot_refs += listed.size();
  base::DictValue out;
  out.Set("generation", refs->generation());
  const uint64_t main_nav_seq =
      model.main_nav_seq > 0 ? model.main_nav_seq : refs->main_nav_seq();
  if (main_nav_seq <=
      static_cast<uint64_t>(std::numeric_limits<int>::max())) {
    out.Set("mainNavSeq", static_cast<int>(main_nav_seq));
  } else {
    out.Set("mainNavSeq", static_cast<double>(main_nav_seq));
  }
  if (!model.main_frame_id.empty()) {
    out.Set("frameId", model.main_frame_id);
  } else if (!model.frames.empty() && !model.frames[0].token.empty()) {
    out.Set("frameId", model.frames[0].token);
  }
  out.Set("viewport", base::ListValue()
                          .Append(std::round(model.viewport.width()))
                          .Append(std::round(model.viewport.height())));
  out.Set("scope", scope == 0 ? "page" : "modal");
  if (scope != 0) {
    ++CliCounts().snapshots_modal;
    base::DictValue modal;
    modal.Set("ref", refs->RefFor(model, scope));
    modal.Set("name", model.items[scope].name);
    out.Set("modal", std::move(modal));
  }
  if (model.focus >= 0 && !model.items[model.focus].hidden) {
    out.Set("focused", refs->RefFor(model, model.focus));
  }
  out.Set("refs", std::move(listed));
  out.Set("truncated", truncated);
  out.Set("counts", base::DictValue()
                        .Set("nodes", static_cast<int>(model.items.size()))
                        .Set("frames", static_cast<int>(model.frames.size()))
                        .Set("interactive", interactive)
                        .Set("occluded",
                             static_cast<int>(occluded_by.size()))
                        .Set("framesTruncated", model.frames_truncated));
  if (render.occlusion_unavailable) {
    out.Set("occlusion", "unavailable");
  } else if (render.occlusion) {
    out.Set("occlusion", static_cast<int>(render.checks));
  }
  return out;
}

base::DictValue RenderSnapshotFromRecord(const PageModel& model,
                                         const PageSnapshotRecord& record,
                                         const std::map<int, int>& occluded_by,
                                         const SnapshotRender& render) {
  base::ListValue listed;
  int interactive = 0;
  for (const PageSnapshotItem& item : record.items) {
    if (item.interactive) {
      ++interactive;
    }
    listed.Append(SerializeSnapshotItem(item));
  }
  CliCounts().snapshot_refs += listed.size();
  base::DictValue out;
  out.Set("generation", record.ref_generation);
  out.Set("mainNavSeq", static_cast<double>(record.main_nav_seq));
  if (!record.frame_id.empty()) {
    out.Set("frameId", record.frame_id);
  }
  out.Set("viewport", base::ListValue()
                          .Append(std::round(record.viewport.width()))
                          .Append(std::round(record.viewport.height())));
  out.Set("scope", record.scope);
  if (record.scope == "modal" && !record.modal_ref.empty()) {
    ++CliCounts().snapshots_modal;
    base::DictValue modal;
    modal.Set("ref", record.modal_ref);
    modal.Set("name", record.modal_name);
    out.Set("modal", std::move(modal));
  }
  if (!record.focused_ref.empty()) {
    out.Set("focused", record.focused_ref);
  }
  out.Set("refs", std::move(listed));
  out.Set("truncated", record.truncated);
  out.Set("counts", base::DictValue()
                        .Set("nodes", static_cast<int>(model.items.size()))
                        .Set("frames", static_cast<int>(model.frames.size()))
                        .Set("interactive", interactive)
                        .Set("occluded",
                             static_cast<int>(occluded_by.size()))
                        .Set("framesTruncated", model.frames_truncated));
  if (render.occlusion_unavailable) {
    out.Set("occlusion", "unavailable");
  } else if (render.occlusion) {
    out.Set("occlusion", static_cast<int>(render.checks));
  }
  return out;
}

base::DictValue FinalizeTabSnapshot(content::WebContents* contents,
                                    const PageModel& model,
                                    RefStore* refs,
                                    const std::map<int, int>& occluded_by,
                                    const SnapshotRender& render,
                                    std::optional<uint64_t> since_gen,
                                    bool delta_only,
                                    size_t max_delta_bytes,
                                    bool allow_file_pages,
                                    bool geometry_only) {
  PageDeltaCache::CreateForWebContents(contents);
  PageDeltaCache* cache = PageDeltaCache::FromWebContents(contents);
  const std::string url = SafePageUrl(contents->GetLastCommittedURL());
  const std::string title =
      ClippedUtf8(base::UTF16ToUTF8(contents->GetTitle()), 512);
  PageSnapshotRecord record =
      CaptureSnapshotRecord(model, refs, occluded_by, render, url, title);

  if (geometry_only) {
    cache->UpdateLatestObserved(std::move(record));
    return base::DictValue();
  }

  if (delta_only || since_gen.has_value()) {
    base::DictValue delta = cache->BuildDelta(since_gen, record, max_delta_bytes);
    bool full_required = delta.FindBool("fullRequired").value_or(false);
    const bool unchanged = delta.FindBool("unchanged").value_or(false);
    if (!full_required) {
      const uint64_t final_gen =
          unchanged ? since_gen.value_or(cache->latest_gen())
                    : cache->next_gen();
      delta.Set("snapshotGen", static_cast<double>(final_gen));
      if (!delta_only) {
        delta.Set("delta", true);
      }
      if (!allow_file_pages) {
        delta.Set("allowFilePages", false);
      }
      std::optional<std::string> final_json = base::WriteJson(delta);
      if (!final_json || final_json->size() > max_delta_bytes) {
        delta = FullRequiredPageDelta(record, since_gen, "oversized");
        full_required = true;
      }
    }
    if (full_required) {
      ++CliCounts().page_deltas_full_fallback;
    } else if (unchanged) {
      ++CliCounts().page_deltas_unchanged;
    }
    if (delta_only) {
      if (full_required) {
        delta.Set("snapshotGen", static_cast<double>(cache->latest_gen()));
        if (!allow_file_pages) {
          delta.Set("allowFilePages", false);
        }
        FitFullRequiredToBudget(&delta, max_delta_bytes);
        return delta;
      }
      if (unchanged) {
        cache->UpdateLatestObserved(std::move(record));
      } else {
        const uint64_t snapshot_gen = cache->Record(std::move(record));
        delta.Set("snapshotGen", static_cast<double>(snapshot_gen));
      }
      return delta;
    }
    if (!full_required) {
      ++CliCounts().page_deltas;
      if (unchanged) {
        cache->UpdateLatestObserved(std::move(record));
      } else {
        const uint64_t snapshot_gen = cache->Record(std::move(record));
        delta.Set("snapshotGen", static_cast<double>(snapshot_gen));
      }
      return delta;
    }
    base::DictValue full =
        RenderSnapshotFromRecord(model, record, occluded_by, render);
    const uint64_t snapshot_gen = cache->Record(std::move(record));
    full.Set("snapshotGen", static_cast<double>(snapshot_gen));
    full.Set("url", url);
    full.Set("title", title);
    full.Set("fullRequired", true);
    if (const std::string* reason = delta.FindString("reason")) {
      full.Set("fullReason", *reason);
    }
    return full;
  }

  base::DictValue full =
      RenderSnapshotFromRecord(model, record, occluded_by, render);
  const uint64_t snapshot_gen = cache->Record(std::move(record));
  full.Set("snapshotGen", static_cast<double>(snapshot_gen));
  full.Set("url", url);
  full.Set("title", title);
  return full;
}

}
