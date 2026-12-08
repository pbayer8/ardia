// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_page_delta.h"

#include <algorithm>
#include <cmath>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/json/json_writer.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "url/gurl.h"

namespace ardia {
namespace {

double RoundTenth(double value) {
  return std::round(value * 10.0) / 10.0;
}

bool SameRect(const gfx::RectF& a, const gfx::RectF& b) {
  return RoundTenth(a.x()) == RoundTenth(b.x()) &&
         RoundTenth(a.y()) == RoundTenth(b.y()) &&
         RoundTenth(a.width()) == RoundTenth(b.width()) &&
         RoundTenth(a.height()) == RoundTenth(b.height());
}

bool SameSize(const gfx::SizeF& a, const gfx::SizeF& b) {
  return std::round(a.width()) == std::round(b.width()) &&
         std::round(a.height()) == std::round(b.height());
}

bool SurvivingOrderMatches(const PageSnapshotRecord& prev,
                           const PageSnapshotRecord& curr) {
  size_t last_prev = 0;
  bool have_surviving = false;
  for (const PageSnapshotItem& item : curr.items) {
    auto found = prev.by_ref.find(item.ref);
    if (found == prev.by_ref.end()) {
      continue;
    }
    if (have_surviving && found->second <= last_prev) {
      return false;
    }
    last_prev = found->second;
    have_surviving = true;
  }
  return true;
}

base::DictValue ModalDict(const PageSnapshotRecord& record) {
  base::DictValue modal;
  modal.Set("ref", record.modal_ref);
  modal.Set("name", record.modal_name);
  return modal;
}

base::DictValue BaseDeltaEnvelope(const PageSnapshotRecord& current,
                                  std::optional<uint64_t> since_gen) {
  base::DictValue out;
  out.Set("snapshotGen", static_cast<double>(current.snapshot_gen));
  if (since_gen) {
    out.Set("sinceGen", static_cast<double>(*since_gen));
  }
  out.Set("frameId", current.frame_id);
  out.Set("mainNavSeq", static_cast<double>(current.main_nav_seq));
  out.Set("generation", current.ref_generation);
  out.Set("url", current.url);
  out.Set("title", current.title);
  out.Set("scope", current.scope);
  out.Set("truncated", current.truncated);
  out.Set("viewport", base::ListValue()
                          .Append(std::round(current.viewport.width()))
                          .Append(std::round(current.viewport.height())));
  if (!current.modal_ref.empty()) {
    out.Set("modal", ModalDict(current));
  } else {
    out.Set("modal", base::Value());
  }
  if (!current.focused_ref.empty()) {
    out.Set("focused", current.focused_ref);
  }
  return out;
}

base::DictValue FullRequiredDelta(const PageSnapshotRecord& current,
                                  std::optional<uint64_t> since_gen,
                                  const char* reason) {
  base::DictValue out = BaseDeltaEnvelope(current, since_gen);
  out.Set("unchanged", false);
  out.Set("fullRequired", true);
  out.Set("reason", reason);
  out.Set("added", base::ListValue());
  out.Set("removed", base::ListValue());
  out.Set("changed", base::ListValue());
  return out;
}

std::optional<base::DictValue> DiffItem(const PageSnapshotItem& prev,
                                        const PageSnapshotItem& curr) {
  base::ListValue fields;
  const bool fp_changed = prev.fp != curr.fp;
  const bool role_changed = prev.role != curr.role;
  const bool name_changed = prev.name != curr.name;
  const bool value_changed = prev.value != curr.value;
  const bool box_changed = !SameRect(prev.box, curr.box);
  const bool visible_changed = !SameRect(prev.visible, curr.visible);
  const bool depth_changed = prev.depth != curr.depth;
  const bool dom_changed = prev.dom != curr.dom;
  const bool interactive_changed = prev.interactive != curr.interactive;
  const bool disabled_changed = prev.disabled != curr.disabled;
  const bool focused_changed = prev.focused != curr.focused;
  const bool checked_changed = prev.checked != curr.checked;
  const bool expanded_changed = prev.expanded != curr.expanded;
  const bool offscreen_changed = prev.offscreen != curr.offscreen;
  const bool redacted_changed = prev.redacted != curr.redacted;
  const bool occluded_changed = prev.occluded_by != curr.occluded_by;
  const bool blocker_changed = prev.blocker != curr.blocker;
  const bool frame_changed =
      prev.frame != curr.frame || prev.frame_token != curr.frame_token;

  if (!fp_changed && !role_changed && !name_changed && !value_changed &&
      !box_changed && !visible_changed && !depth_changed && !dom_changed &&
      !interactive_changed && !disabled_changed && !focused_changed &&
      !checked_changed && !expanded_changed && !offscreen_changed &&
      !redacted_changed && !occluded_changed && !blocker_changed &&
      !frame_changed) {
    return std::nullopt;
  }

  if (role_changed) fields.Append("role");
  if (name_changed) fields.Append("name");
  if (value_changed) fields.Append("value");
  if (box_changed) fields.Append("box");
  if (visible_changed) fields.Append("visible");
  if (depth_changed) fields.Append("depth");
  if (dom_changed) fields.Append("node");
  if (interactive_changed) fields.Append("interactive");
  if (disabled_changed) fields.Append("disabled");
  if (focused_changed) fields.Append("focused");
  if (checked_changed) fields.Append("checked");
  if (expanded_changed) fields.Append("expanded");
  if (offscreen_changed) fields.Append("offscreen");
  if (redacted_changed) fields.Append("redacted");
  if (occluded_changed) fields.Append("occludedBy");
  if (blocker_changed) fields.Append("blocker");
  if (frame_changed) fields.Append("frame");
  if (fp_changed && fields.empty()) fields.Append("fp");

  base::DictValue row = SerializeSnapshotItem(curr);
  row.Set("changes", std::move(fields));
  return row;
}

}

std::string SafePageUrl(const GURL& url) {
  if (!url.is_valid()) {
    return std::string();
  }
  if (url.SchemeIsHTTPOrHTTPS() || url.SchemeIsFile()) {
    GURL::Replacements strip;
    strip.ClearUsername();
    strip.ClearPassword();
    return ClippedUtf8(url.ReplaceComponents(strip).spec(), 2048);
  }
  if (url.IsAboutBlank()) {
    return "about:blank";
  }
  return ClippedUtf8(std::string(url.scheme()) + ":", 64);
}

base::DictValue BoundsValue(const gfx::RectF& box) {
  return base::DictValue()
      .Set("x", RoundTenth(box.x()))
      .Set("y", RoundTenth(box.y()))
      .Set("width", RoundTenth(box.width()))
      .Set("height", RoundTenth(box.height()));
}

base::DictValue FullRequiredPageDelta(const PageSnapshotRecord& current,
                                      std::optional<uint64_t> since_gen,
                                      const char* reason) {
  return FullRequiredDelta(current, since_gen, reason);
}

void FitFullRequiredToBudget(base::DictValue* delta, size_t max_bytes) {
  auto fits = [&]() {
    auto json = base::WriteJson(*delta);
    return json && json->size() <= max_bytes;
  };
  if (fits()) return;
  delta->Set("title", std::string());
  if (fits()) return;
  if (base::DictValue* modal = delta->FindDict("modal")) {
    modal->Set("name", std::string());
    if (fits()) return;
  }
  if (std::string* url = delta->FindString("url"); url && !url->empty()) {
    size_t len = url->size();
    while (len > 0 && !fits()) {
      len /= 2;
      delta->Set("url", ClippedUtf8(*url, len));
      url = delta->FindString("url");
    }
    if (fits()) return;
  }
  delta->Set("title", std::string());
  delta->Set("url", std::string());
  delta->Set("frameId", std::string());
}

base::DictValue SerializeSnapshotItem(const PageSnapshotItem& item) {
  base::DictValue row;
  row.Set("ref", item.ref);
  row.Set("role", item.role);
  if (!item.name.empty()) row.Set("name", item.name);
  if (!item.value.empty() && item.value != item.name) row.Set("value", item.value);
  if (item.redacted) row.Set("redacted", true);
  row.Set("box", BoxValue(item.box));
  row.Set("bounds", BoundsValue(item.box));
  row.Set("depth", item.depth);
  if (item.frame > 0) {
    row.Set("frame", item.frame);
    if (!item.frame_token.empty()) row.Set("frameToken", item.frame_token);
  }
  if (item.disabled) row.Set("disabled", true);
  if (item.checked >= 0) {
    if (item.checked == 2) row.Set("checked", "mixed");
    else row.Set("checked", item.checked == 1);
  }
  if (item.expanded >= 0) row.Set("expanded", item.expanded == 1);
  if (item.focused) row.Set("focused", true);
  if (item.offscreen) row.Set("offscreen", true);
  if (item.interactive) {
    row.Set("fp", item.fp);
    if (item.dom > 0) row.Set("node", item.dom);
  }
  if (!item.occluded_by.empty()) row.Set("occludedBy", item.occluded_by);
  if (item.blocker) row.Set("blocker", true);
  return row;
}

PageSnapshotRecord CaptureSnapshotRecord(
    const PageModel& model,
    RefStore* refs,
    const std::map<int, int>& occluded_by,
    const SnapshotRender& render,
    const std::string& url,
    const std::string& title) {
  PageSnapshotRecord record;
  record.main_nav_seq = refs->main_nav_seq();
  record.ref_generation = refs->generation();
  if (!model.frames.empty()) {
    record.frame_id = model.frames[0].token;
  }
  record.url = url;
  record.title = title;
  record.viewport = model.viewport;
  record.interactive_only = render.interactive_only;
  record.whole_page = render.scope == 0 && model.modal >= 0;
  record.occlusion = render.occlusion;
  record.max_refs = render.max_refs;
  record.max_text = render.max_text;
  record.truncated = model.items_truncated;
  const int scope = render.scope;
  record.scope = scope == 0 ? "page" : "modal";
  if (scope != 0 && scope < static_cast<int>(model.items.size())) {
    record.modal_ref = refs->RefFor(model, scope);
    record.modal_name = model.items[scope].name;
  }
  if (model.focus >= 0 &&
      model.focus < static_cast<int>(model.items.size()) &&
      !model.items[model.focus].hidden) {
    record.focused_ref = refs->RefFor(model, model.focus);
  }
  std::set<int> blockers;
  for (const auto& [item, blocker] : occluded_by) {
    blockers.insert(blocker);
  }
  size_t bytes = 0;
  const int base_depth =
      scope >= 0 && scope < static_cast<int>(model.items.size())
          ? model.items[scope].depth
          : 0;
  for (size_t i = 0; i < model.items.size(); ++i) {
    const int index = static_cast<int>(i);
    const AxItem& item = model.items[i];
    if (item.hidden || !model.IsAncestor(scope, index)) {
      continue;
    }
    const bool blocker = blockers.contains(index);
    bool include = item.interactive || blocker;
    if (!include && !render.interactive_only) {
      include = item.structural || item.frame_host ||
                (item.text &&
                 !(item.parent >= 0 &&
                   (model.items[item.parent].interactive ||
                    model.items[item.parent].role == "heading") &&
                   model.items[item.parent].name == item.name));
    }
    if (!include) {
      continue;
    }
    if (record.items.size() >= render.max_refs || bytes >= render.max_text) {
      record.truncated = true;
      break;
    }
    PageSnapshotItem entry;
    entry.ref = refs->RefFor(model, index);
    entry.fp = Fingerprint(item);
    entry.role = item.text ? std::string("text") : item.role;
    entry.name = item.name;
    entry.value = item.value;
    entry.box = item.box;
    entry.visible = item.visible;
    entry.depth = item.depth - base_depth;
    entry.frame = item.frame;
    if (item.frame >= 0 &&
        static_cast<size_t>(item.frame) < model.frames.size()) {
      entry.frame_token = model.frames[item.frame].token;
    }
    entry.dom = item.dom;
    entry.disabled = item.disabled;
    entry.focused = item.focused;
    entry.checked = item.checked;
    entry.expanded = item.expanded;
    entry.offscreen = !model.InViewport(index);
    entry.redacted = item.redacted;
    entry.interactive = item.interactive;
    auto occluded = occluded_by.find(index);
    if (occluded != occluded_by.end()) {
      entry.occluded_by = refs->RefFor(model, occluded->second);
    }
    entry.blocker = blocker;
    bytes += item.name.size() + item.value.size() + 48;
    const size_t pos = record.items.size();
    record.by_ref[entry.ref] = pos;
    record.items.push_back(std::move(entry));
  }
  return record;
}

PageDeltaHistory::PageDeltaHistory() = default;

PageDeltaHistory::~PageDeltaHistory() = default;

uint64_t PageDeltaHistory::Record(PageSnapshotRecord record) {
  const uint64_t gen = next_gen_++;
  record.snapshot_gen = gen;
  if (record.by_ref.size() != record.items.size()) {
    record.by_ref.clear();
    for (size_t i = 0; i < record.items.size(); ++i) {
      record.by_ref[record.items[i].ref] = i;
    }
  }
  latest_gen_ = gen;
  latest_observed_.reset();
  history_.push_back(std::move(record));
  while (history_.size() > kMaxPageDeltaHistory) {
    history_.pop_front();
  }
  return gen;
}

void PageDeltaHistory::UpdateLatestObserved(PageSnapshotRecord record) {
  if (record.by_ref.size() != record.items.size()) {
    record.by_ref.clear();
    for (size_t i = 0; i < record.items.size(); ++i) {
      record.by_ref[record.items[i].ref] = i;
    }
  }
  latest_observed_ = std::move(record);
}

void PageDeltaHistory::Invalidate() {
  history_.clear();
  latest_observed_.reset();
  latest_gen_ = 0;
}

const PageSnapshotRecord* PageDeltaHistory::Find(uint64_t snapshot_gen) const {
  for (auto it = history_.rbegin(); it != history_.rend(); ++it) {
    if (it->snapshot_gen == snapshot_gen) {
      return &*it;
    }
  }
  return nullptr;
}

const PageSnapshotRecord* PageDeltaHistory::Latest() const {
  return history_.empty() ? nullptr : &history_.back();
}

const PageSnapshotRecord* PageDeltaHistory::LatestGeometry() const {
  if (latest_observed_) {
    return &*latest_observed_;
  }
  return Latest();
}

base::DictValue PageDeltaHistory::BuildDelta(
    std::optional<uint64_t> since_gen,
    const PageSnapshotRecord& current,
    size_t max_bytes) const {
  const PageSnapshotRecord* baseline = nullptr;
  if (since_gen) {
    if (*since_gen == 0 || *since_gen >= next_gen_) {
      return FullRequiredDelta(current, since_gen, "stale");
    }
    baseline = Find(*since_gen);
    if (!baseline) {
      const char* reason =
          history_.empty() ? "invalidated"
                           : (*since_gen < history_.front().snapshot_gen
                                  ? "evicted"
                                  : "stale");
      return FullRequiredDelta(current, since_gen, reason);
    }
  } else {
    baseline = Latest();
    if (!baseline) {
      return FullRequiredDelta(current, std::nullopt, "no_baseline");
    }
    since_gen = baseline->snapshot_gen;
  }

  if (baseline->main_nav_seq != current.main_nav_seq ||
      baseline->ref_generation != current.ref_generation ||
      baseline->frame_id != current.frame_id) {
    return FullRequiredDelta(current, since_gen, "navigated");
  }
  if (baseline->interactive_only != current.interactive_only ||
      baseline->whole_page != current.whole_page ||
      baseline->occlusion != current.occlusion ||
      baseline->max_refs != current.max_refs ||
      baseline->max_text != current.max_text) {
    return FullRequiredDelta(current, since_gen, "options_changed");
  }
  if (!SurvivingOrderMatches(*baseline, current)) {
    return FullRequiredDelta(current, since_gen, "reordered");
  }

  base::ListValue added;
  base::ListValue removed;
  base::ListValue changed;

  std::string last_surviving;
  for (const PageSnapshotItem& item : current.items) {
    auto found = baseline->by_ref.find(item.ref);
    if (found == baseline->by_ref.end()) {
      if (added.size() + changed.size() >= kMaxPageDeltaEntries) {
        return FullRequiredDelta(current, since_gen, "oversized");
      }
      base::DictValue row = SerializeSnapshotItem(item);
      if (last_surviving.empty()) {
        row.Set("after", base::Value());
      } else {
        row.Set("after", last_surviving);
      }
      added.Append(std::move(row));
      continue;
    }
    last_surviving = item.ref;
    const PageSnapshotItem& prev = baseline->items[found->second];
    if (std::optional<base::DictValue> diff = DiffItem(prev, item)) {
      if (added.size() + changed.size() >= kMaxPageDeltaEntries) {
        return FullRequiredDelta(current, since_gen, "oversized");
      }
      changed.Append(std::move(*diff));
    }
  }

  for (const PageSnapshotItem& prev : baseline->items) {
    if (!current.by_ref.contains(prev.ref)) {
      if (added.size() + changed.size() + removed.size() >=
          kMaxPageDeltaEntries) {
        return FullRequiredDelta(current, since_gen, "oversized");
      }
      removed.Append(prev.ref);
    }
  }

  const size_t touched = added.size() + changed.size();
  if (current.items.size() > 20 && touched * 5 > current.items.size() * 4) {
    return FullRequiredDelta(current, since_gen, "oversized");
  }

  const bool unchanged =
      added.empty() && removed.empty() && changed.empty() &&
      baseline->url == current.url && baseline->title == current.title &&
      baseline->scope == current.scope &&
      baseline->modal_ref == current.modal_ref &&
      baseline->modal_name == current.modal_name &&
      baseline->focused_ref == current.focused_ref &&
      SameSize(baseline->viewport, current.viewport) &&
      baseline->truncated == current.truncated;

  base::DictValue out = BaseDeltaEnvelope(current, since_gen);
  out.Set("unchanged", unchanged);
  out.Set("fullRequired", false);
  out.Set("added", std::move(added));
  out.Set("removed", std::move(removed));
  out.Set("changed", std::move(changed));
  std::optional<std::string> serialized = base::WriteJson(out);
  if (!serialized || serialized->size() > max_bytes) {
    base::DictValue fallback = FullRequiredDelta(current, since_gen, "oversized");
    FitFullRequiredToBudget(&fallback, max_bytes);
    return fallback;
  }
  return out;
}

PageDeltaCache::PageDeltaCache(content::WebContents* contents)
    : content::WebContentsUserData<PageDeltaCache>(*contents),
      content::WebContentsObserver(contents) {
  policy_ = std::make_unique<CliPolicyWatch>(
      contents, base::BindRepeating(&PageDeltaCache::Invalidate,
                                    weak_factory_.GetWeakPtr()));
}

PageDeltaCache::~PageDeltaCache() = default;

uint64_t PageDeltaCache::Record(PageSnapshotRecord record) {
  return history_.Record(std::move(record));
}

void PageDeltaCache::UpdateLatestObserved(PageSnapshotRecord record) {
  history_.UpdateLatestObserved(std::move(record));
}

base::DictValue PageDeltaCache::BuildDelta(
    std::optional<uint64_t> since_gen,
    const PageSnapshotRecord& current,
    size_t max_bytes) const {
  return history_.BuildDelta(since_gen, current, max_bytes);
}

void PageDeltaCache::Invalidate() {
  history_.Invalidate();
}

uint64_t PageDeltaCache::LatestGenOf(content::WebContents* contents) {
  if (!contents) {
    return 0;
  }
  const PageDeltaCache* cache = PageDeltaCache::FromWebContents(contents);
  return cache ? cache->latest_gen() : 0;
}

std::vector<PageSnapshotItem> PageDeltaCache::LatestVisibleInteractiveOf(
    content::WebContents* contents) {
  std::vector<PageSnapshotItem> out;
  if (!contents) {
    return out;
  }
  const PageDeltaCache* cache = PageDeltaCache::FromWebContents(contents);
  const PageSnapshotRecord* latest = cache ? cache->latest_geometry() : nullptr;
  if (!latest) {
    return out;
  }
  for (const PageSnapshotItem& item : latest->items) {
    if (item.interactive && !item.offscreen && !item.box.IsEmpty()) {
      out.push_back(item);
    }
  }
  return out;
}

void PageDeltaCache::DidFinishNavigation(
    content::NavigationHandle* navigation) {
  if (navigation->HasCommitted() && !navigation->IsSameDocument() &&
      navigation->IsInPrimaryMainFrame()) {
    Invalidate();
  }
}

void PageDeltaCache::PrimaryPageChanged(content::Page&) {
  Invalidate();
}

void PageDeltaCache::RenderFrameHostChanged(
    content::RenderFrameHost* old_host,
    content::RenderFrameHost* new_host) {
  if ((old_host && old_host->IsInPrimaryMainFrame()) ||
      (new_host && new_host->IsInPrimaryMainFrame())) {
    Invalidate();
  }
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(PageDeltaCache);

}
