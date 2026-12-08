#include <cstdio>
#include <cstdlib>
#include <functional>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

#include "base/functional/bind.h"
#include "base/json/json_writer.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "chrome/browser/ardia/ac_cli_tab_ops_internal.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "ui/gfx/geometry/rect_f.h"

namespace ardia {

static std::map<CliPolicyWatch*, std::function<void()>> g_policy_watches;

EngineCliCounts& CliCounts() {
  static EngineCliCounts c;
  return c;
}
base::DictValue EngineCliTotals() { return base::DictValue(); }
int RegisterCliOp(std::string_view, base::OnceClosure) { return 1; }
void FinishCliOp(int) {}
int CancelCliOps(std::string_view) { return 0; }
int CancelAllCliOps() { return 0; }
std::optional<std::string> CliTabRefusal(content::WebContents*) { return std::nullopt; }
bool CliFrameRefused(content::RenderFrameHost*) { return false; }
bool CliAnyFrameRefused(content::WebContents*) { return false; }
bool CliShowsLocalFile(content::WebContents*) { return false; }
bool CliRefusedUrl(const GURL&) { return false; }
bool CliPluginRefusedUrl(const GURL&) { return false; }
bool CliShowsPluginRefusedUrl(content::WebContents*) { return false; }
bool CliRemoteDebuggingAllowed() { return true; }
bool ValidCliOwner(std::string_view) { return true; }

CliPolicyWatch::CliPolicyWatch(content::WebContents*, base::RepeatingClosure changed)
    : changed_(std::move(changed)) {
  g_policy_watches[this] = [this]() { this->Changed(); };
}
CliPolicyWatch::~CliPolicyWatch() { g_policy_watches.erase(this); }
void CliPolicyWatch::Changed() {
  changed_.Run();
  ++pending_rechecks_;
}
void CliPolicyWatch::MatcherInstalled() {}
void CliPolicyWatch::Settled() {
  if (pending_rechecks_ > 0) --pending_rechecks_;
}

static void FirePolicyChanged() {
  std::vector<CliPolicyWatch*> list;
  for (const auto& [k, v] : g_policy_watches) list.push_back(k);
  for (auto* w : list) {
    auto it = g_policy_watches.find(w);
    if (it != g_policy_watches.end()) it->second();
  }
}

}

namespace {

ardia::PageModel MakeModel(const std::string& main_token,
                           std::vector<ardia::AxItem> items,
                           bool with_child_frame = false) {
  ardia::PageModel m;
  m.viewport = gfx::SizeF(1280.0f, 720.0f);
  ardia::AxFrame f0;
  f0.token = main_token;
  f0.parent = -1;
  f0.reachable = true;
  m.frames.push_back(f0);
  if (with_child_frame) {
    ardia::AxFrame f1;
    f1.token = "CHILD-F2";
    f1.parent = 0;
    f1.reachable = true;
    m.frames.push_back(f1);
  }
  ardia::AxItem root;
  root.parent = -1;
  root.depth = 0;
  root.frame = 0;
  root.dom = 1000;
  root.role = "RootWebArea";
  root.box = gfx::RectF(0, 0, 1280, 720);
  root.visible = root.box;
  m.items.push_back(root);
  for (auto& it : items) {
    it.parent = 0;
    it.depth = 1;
    m.items[0].children.push_back(static_cast<int>(m.items.size()));
    m.items.push_back(std::move(it));
  }
  for (size_t i = 0; i < m.items.size(); ++i) {
    m.by_dom[{m.items[i].frame, m.items[i].dom}] = static_cast<int>(i);
  }
  return m;
}

ardia::AxItem MakeItem(int dom,
                       int frame,
                       std::string role,
                       std::string name,
                       gfx::RectF box,
                       bool interactive = true) {
  ardia::AxItem it;
  it.dom = dom;
  it.frame = frame;
  it.role = std::move(role);
  it.name = std::move(name);
  it.box = box;
  it.visible = box;
  it.interactive = interactive;
  return it;
}

void TestNormalizeRefAndRefStoreNavEpoch() {
  CHECK(ardia::NormalizeRef("e42") == "e42");
  CHECK(ardia::NormalizeRef("@e42") == "e42");
  CHECK(ardia::NormalizeRef("") == "");
  CHECK(ardia::NormalizeRef("@") == "@");

  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-F1";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  ardia::RefStore::CreateForWebContents(&wc);
  auto* store = ardia::RefStore::FromWebContents(&wc);
  CHECK(store != nullptr);
  CHECK(store->main_nav_seq() == 1);
  CHECK(ardia::RefStore::MainNavSeqOf(&wc) == 1);

  auto model = MakeModel(
      "MAIN-F1",
      {MakeItem(10, 0, "button", "Buy", gfx::RectF(10, 20, 120, 40))});
  const std::string ref = store->RefFor(model, 1);
  CHECK(ref == "e1");
  auto box1 = store->LookupBox("e1");
  auto box2 = store->LookupBox("@e1");
  CHECK(box1.has_value() && box2.has_value());
  CHECK(box1->x() == 10.0f && box1->width() == 120.0f);
  CHECK(box2->y() == 20.0f && box2->height() == 40.0f);
  CHECK(!store->LookupBox("e999").has_value());

  content::NavigationHandle same_doc;
  same_doc.same_doc = true;
  same_doc.committed = true;
  same_doc.primary_main = true;
  wc.NotifyDidFinishNavigation(&same_doc);
  CHECK(store->main_nav_seq() == 1);
  CHECK(store->LookupBox("@e1").has_value());

  content::NavigationHandle sub_nav;
  sub_nav.same_doc = false;
  sub_nav.committed = true;
  sub_nav.primary_main = false;
  wc.NotifyDidFinishNavigation(&sub_nav);
  CHECK(store->main_nav_seq() == 1);

  content::NavigationHandle cross_doc;
  cross_doc.same_doc = false;
  cross_doc.committed = true;
  cross_doc.primary_main = true;
  wc.NotifyDidFinishNavigation(&cross_doc);
  CHECK(store->main_nav_seq() == 2);
  CHECK(ardia::RefStore::MainNavSeqOf(&wc) == 2);
  CHECK(!store->LookupBox("e1").has_value());
}

void TestPageDeltaHistoryDiffsAndFallbacks() {
  ardia::PageDeltaHistory hist;

  auto make_snap_item = [](std::string ref, std::string role, std::string name,
                           std::string value, gfx::RectF box, int frame,
                           std::string frame_token) {
    ardia::PageSnapshotItem it;
    it.ref = std::move(ref);
    it.role = std::move(role);
    it.name = std::move(name);
    it.value = std::move(value);
    it.box = box;
    it.visible = box;
    it.interactive = true;
    it.frame = frame;
    it.frame_token = std::move(frame_token);
    return it;
  };

  ardia::PageSnapshotRecord r1;
  r1.url = "https://app.example/home";
  r1.title = "Home";
  r1.frame_id = "MAIN-F1";
  r1.main_nav_seq = 1;
  r1.interactive_only = false;
  r1.whole_page = false;
  r1.occlusion = false;
  auto reindex = [](ardia::PageSnapshotRecord& rec) {
    rec.by_ref.clear();
    for (size_t i = 0; i < rec.items.size(); ++i) {
      rec.by_ref[rec.items[i].ref] = i;
    }
  };
  r1.items.push_back(
      make_snap_item("e1", "button", "Save", "", gfx::RectF(10, 10, 80, 30), 0, "MAIN-F1"));
  r1.items.push_back(make_snap_item("e2", "textbox", "Email", "a@b.com",
                                    gfx::RectF(10, 50, 200, 32), 1, "CHILD-F2"));
  reindex(r1);
  const uint64_t g1 = hist.Record(r1);
  CHECK(g1 == 1);

  r1.snapshot_gen = g1;
  auto d_same = hist.BuildDelta(g1, r1, 65536);
  CHECK(d_same.FindBool("unchanged").value_or(false));
  CHECK(!d_same.FindBool("fullRequired").value_or(true));
  CHECK(*d_same.FindString("frameId") == "MAIN-F1");
  CHECK(d_same.FindDouble("mainNavSeq").value_or(0) == 1.0);
  CHECK(d_same.FindDouble("snapshotGen").value_or(0) == 1.0);

  auto r2 = r1;
  r2.items[0].disabled = true;
  r2.items[0].name = "Saving...";
  r2.items.erase(r2.items.begin() + 1);
  r2.items.push_back(make_snap_item("e3", "link", "Cancel", "",
                                    gfx::RectF(100, 10, 60, 30), 0, "MAIN-F1"));
  reindex(r2);
  const uint64_t g2 = hist.Record(r2);
  CHECK(g2 == 2);
  r2.snapshot_gen = g2;

  auto d_diff = hist.BuildDelta(g1, r2, 65536);
  CHECK(!d_diff.FindBool("unchanged").value_or(true));
  CHECK(!d_diff.FindBool("fullRequired").value_or(true));
  CHECK(d_diff.FindDouble("snapshotGen").value_or(0) == 2.0);
  CHECK(d_diff.FindDouble("sinceGen").value_or(0) == 1.0);
  const auto* added = d_diff.FindList("added");
  const auto* changed = d_diff.FindList("changed");
  const auto* removed = d_diff.FindList("removed");
  CHECK(added && added->size() == 1);
  CHECK(*(*added)[0].GetDict().FindString("ref") == "e3");
  CHECK((*added)[0].GetDict().FindDict("bounds") != nullptr);
  CHECK(changed && changed->size() == 1);
  CHECK(*(*changed)[0].GetDict().FindString("ref") == "e1");
  CHECK((*changed)[0].GetDict().FindBool("disabled").value_or(false));
  CHECK(removed && removed->size() == 1);
  CHECK((*removed)[0].GetString() == "e2");

  auto d_zero = hist.BuildDelta(0, r2, 65536);
  CHECK(d_zero.FindBool("fullRequired").value_or(false));

  auto d_future = hist.BuildDelta(99, r2, 65536);
  CHECK(d_future.FindBool("fullRequired").value_or(false));

  auto r_opts = r2;
  r_opts.interactive_only = true;
  auto d_opts = hist.BuildDelta(g1, r_opts, 65536);
  CHECK(d_opts.FindBool("fullRequired").value_or(false));

  auto d_tiny = hist.BuildDelta(g1, r2, 16);
  CHECK(d_tiny.FindBool("fullRequired").value_or(false));

  for (int i = 0; i < 12; ++i) {
    auto rn = r2;
    rn.title = "Step " + std::to_string(i);
    hist.Record(rn);
  }
  auto d_evicted = hist.BuildDelta(g1, r2, 65536);
  CHECK(d_evicted.FindBool("fullRequired").value_or(false));
}

void TestPageDeltaCacheAndFinalizeTabSnapshot() {
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-A";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.committed_url = GURL("https://user:pass@site.example/path?token=xyz#sec");
  wc.title = u"Shop";
  ardia::RefStore::CreateForWebContents(&wc);
  ardia::PageDeltaCache::CreateForWebContents(&wc);
  auto* refs_store = ardia::RefStore::FromWebContents(&wc);

  auto m1 = MakeModel(
      "MAIN-A",
      {MakeItem(1, 0, "button", "Add", gfx::RectF(5, 5, 100, 30)),
       MakeItem(2, 1, "textbox", "Note", gfx::RectF(5, 45, 200, 30))},
      true);

  std::map<int, int> occluded;
  ardia::SnapshotRender render;
  base::DictValue full = ardia::FinalizeTabSnapshot(
      &wc, m1, refs_store, occluded, render, std::nullopt, false, 65536);
  CHECK(*full.FindString("url") == "https://site.example/path?token=xyz#sec");
  CHECK(*full.FindString("frameId") == "MAIN-A");
  CHECK(full.FindDouble("mainNavSeq").value_or(0) == 1.0);
  const uint64_t gen1 = static_cast<uint64_t>(full.FindDouble("snapshotGen").value_or(0));
  CHECK(gen1 == 1);
  const auto* refs = full.FindList("refs");
  CHECK(refs && refs->size() == 2);
  CHECK((*refs)[1].GetDict().FindInt("frame").value_or(-1) == 1);
  CHECK(*(*refs)[1].GetDict().FindString("frameToken") == "CHILD-F2");
  CHECK((*refs)[0].GetDict().FindDict("bounds") != nullptr);

  auto latest_items = ardia::PageDeltaCache::LatestVisibleInteractiveOf(&wc);
  CHECK(latest_items.size() == 2);

  base::DictValue unchanged = ardia::FinalizeTabSnapshot(
      &wc, m1, refs_store, occluded, render, gen1, false, 65536);
  CHECK(unchanged.FindBool("unchanged").value_or(false));
  CHECK(!unchanged.FindBool("fullRequired").value_or(true));
  CHECK(unchanged.FindList("refs") == nullptr);

  auto m2 = m1;
  m2.items[1].name = "Added";
  base::DictValue delta = ardia::FinalizeTabSnapshot(
      &wc, m2, refs_store, occluded, render, gen1, false, 65536);
  CHECK(!delta.FindBool("unchanged").value_or(true));
  CHECK(!delta.FindBool("fullRequired").value_or(true));
  CHECK(delta.FindList("changed") && delta.FindList("changed")->size() == 1);
  CHECK(delta.FindList("refs") == nullptr);

  content::RenderFrameHost sub_old;
  sub_old.primary_main = false;
  sub_old.token = "SUB-OLD";
  content::RenderFrameHost sub_new;
  sub_new.primary_main = false;
  sub_new.token = "SUB-NEW";
  content::NavigationHandle sub_nav;
  sub_nav.same_doc = false;
  sub_nav.committed = true;
  sub_nav.primary_main = false;
  sub_nav.frame = &sub_new;
  wc.NotifyDidFinishNavigation(&sub_nav);
  wc.NotifyRenderFrameHostChanged(&sub_old, &sub_new);
  CHECK(ardia::RefStore::MainNavSeqOf(&wc) == 1);
  base::DictValue after_sub = ardia::FinalizeTabSnapshot(
      &wc, m2, refs_store, occluded, render, gen1, true, 65536);
  CHECK(!after_sub.FindBool("fullRequired").value_or(true));
  CHECK(after_sub.FindList("changed") && after_sub.FindList("changed")->size() == 1);

  content::NavigationHandle nav;
  nav.same_doc = false;
  nav.committed = true;
  nav.primary_main = true;
  wc.NotifyDidFinishNavigation(&nav);
  CHECK(ardia::RefStore::MainNavSeqOf(&wc) == 2);

  base::DictValue after_nav = ardia::FinalizeTabSnapshot(
      &wc, m2, refs_store, occluded, render, gen1, false, 65536);
  CHECK(after_nav.FindBool("fullRequired").value_or(false));
  CHECK(after_nav.FindList("refs") != nullptr);
  CHECK(after_nav.FindDouble("mainNavSeq").value_or(0) == 2.0);

  const uint64_t gen_post_nav =
      static_cast<uint64_t>(after_nav.FindDouble("snapshotGen").value_or(0));
  ardia::FirePolicyChanged();
  base::DictValue after_policy = ardia::FinalizeTabSnapshot(
      &wc, m2, refs_store, occluded, render, gen_post_nav, true, 65536);
  CHECK(after_policy.FindBool("fullRequired").value_or(false));
  const uint64_t latest_after_fail = ardia::PageDeltaCache::LatestGenOf(&wc);
  CHECK(latest_after_fail == 0);
  base::DictValue second_after_policy = ardia::FinalizeTabSnapshot(
      &wc, m2, refs_store, occluded, render, gen_post_nav, true, 65536);
  CHECK(second_after_policy.FindBool("fullRequired").value_or(false));

  ardia::AxItem heading =
      MakeItem(12, 0, "heading", "Title", gfx::RectF(10, 50, 120, 30), false);
  heading.structural = true;
  auto m_dom0 = MakeModel(
      "MAIN-A",
      {MakeItem(11, 0, "button", "First", gfx::RectF(10, 30, 80, 20)),
       std::move(heading),
       MakeItem(0, 0, "button", "Anonymous", gfx::RectF(10, 10, 80, 30))});
  ardia::SnapshotRender full_render;
  full_render.interactive_only = false;
  base::DictValue full_dom0 = ardia::FinalizeTabSnapshot(
      &wc, m_dom0, refs_store, occluded, full_render, std::nullopt, false, 65536);
  const uint64_t dom0_gen =
      static_cast<uint64_t>(full_dom0.FindDouble("snapshotGen").value_or(0));
  const auto* dom0_refs = full_dom0.FindList("refs");
  CHECK(dom0_refs && dom0_refs->size() == 3);
  const auto* cached = ardia::PageDeltaCache::FromWebContents(&wc)->latest();
  CHECK(cached && cached->items.size() == 3);
  CHECK(*(*dom0_refs)[0].GetDict().FindString("ref") == cached->items[0].ref);
  CHECK(*(*dom0_refs)[1].GetDict().FindString("ref") == cached->items[1].ref);
  CHECK(*(*dom0_refs)[2].GetDict().FindString("ref") == cached->items[2].ref);

  auto m_flip = m_dom0;
  m_flip.items[2].interactive = true;
  base::DictValue flipped = ardia::FinalizeTabSnapshot(
      &wc, m_flip, refs_store, occluded, full_render, dom0_gen, true, 65536);
  CHECK(!flipped.FindBool("unchanged").value_or(true));
  CHECK(flipped.FindList("changed") && flipped.FindList("changed")->size() == 1);

  auto m_reordered = m_dom0;
  std::swap(m_reordered.items[1], m_reordered.items[2]);
  base::DictValue reordered = ardia::FinalizeTabSnapshot(
      &wc, m_reordered, refs_store, occluded, full_render, dom0_gen, true, 65536);
  CHECK(reordered.FindBool("fullRequired").value_or(false));
  CHECK(*reordered.FindString("reason") == "reordered");

  auto m_viewport = m_dom0;
  m_viewport.viewport = gfx::SizeF(800.0f, 600.0f);
  base::DictValue vp_diff = ardia::FinalizeTabSnapshot(
      &wc, m_viewport, refs_store, occluded, full_render, dom0_gen, true, 65536);
  CHECK(!vp_diff.FindBool("unchanged").value_or(true));

  auto m_escaped = m_dom0;
  m_escaped.items[1].name = std::string(150, '"');
  base::DictValue escaped_small = ardia::FinalizeTabSnapshot(
      &wc, m_escaped, refs_store, occluded, full_render, dom0_gen, true, 400);
  CHECK(escaped_small.FindBool("fullRequired").value_or(false));
  CHECK(*escaped_small.FindString("reason") == "oversized");

  auto m_ab = MakeModel(
      "MAIN-A",
      {MakeItem(21, 0, "button", "A", gfx::RectF(10, 10, 80, 30)),
       MakeItem(22, 0, "button", "B", gfx::RectF(10, 50, 80, 30))});
  base::DictValue ab_full = ardia::FinalizeTabSnapshot(
      &wc, m_ab, refs_store, occluded, render, std::nullopt, false, 65536);
  const uint64_t ab_gen =
      static_cast<uint64_t>(ab_full.FindDouble("snapshotGen").value_or(0));

  const auto* ab_refs = ab_full.FindList("refs");
  CHECK(ab_refs && ab_refs->size() == 2);
  const std::string ref_a = *(*ab_refs)[0].GetDict().FindString("ref");
  const std::string ref_b = *(*ab_refs)[1].GetDict().FindString("ref");

  auto m_acb = MakeModel(
      "MAIN-A",
      {MakeItem(21, 0, "button", "A", gfx::RectF(10, 10, 80, 30)),
       MakeItem(23, 0, "button", "C", gfx::RectF(10, 30, 80, 20)),
       MakeItem(22, 0, "button", "B", gfx::RectF(10, 50, 80, 30))});
  base::DictValue acb_delta = ardia::FinalizeTabSnapshot(
      &wc, m_acb, refs_store, occluded, render, ab_gen, true, 65536);
  CHECK(!acb_delta.FindBool("fullRequired").value_or(true));
  const auto* acb_added = acb_delta.FindList("added");
  CHECK(acb_added && acb_added->size() == 1);
  CHECK(*(*acb_added)[0].GetDict().FindString("after") == ref_a);

  auto m_cab = MakeModel(
      "MAIN-A",
      {MakeItem(25, 0, "button", "Toast", gfx::RectF(10, 0, 80, 20)),
       MakeItem(21, 0, "button", "A", gfx::RectF(10, 10, 80, 30)),
       MakeItem(22, 0, "button", "B", gfx::RectF(10, 50, 80, 30))});
  base::DictValue cab_delta = ardia::FinalizeTabSnapshot(
      &wc, m_cab, refs_store, occluded, render, ab_gen, true, 65536);
  CHECK(!cab_delta.FindBool("fullRequired").value_or(true));
  const auto* cab_added = cab_delta.FindList("added");
  CHECK(cab_added && cab_added->size() == 1);
  const base::Value* cab_after = (*cab_added)[0].GetDict().Find("after");
  CHECK(cab_after && cab_after->type() == base::Value::Type::NONE);

  auto m_abc = MakeModel(
      "MAIN-A",
      {MakeItem(21, 0, "button", "A", gfx::RectF(10, 10, 80, 30)),
       MakeItem(22, 0, "button", "B", gfx::RectF(10, 50, 80, 30)),
       MakeItem(24, 0, "button", "D", gfx::RectF(10, 90, 80, 30))});
  base::DictValue abc_delta = ardia::FinalizeTabSnapshot(
      &wc, m_abc, refs_store, occluded, render, ab_gen, true, 65536);
  CHECK(!abc_delta.FindBool("fullRequired").value_or(true));
  const auto* abc_added = abc_delta.FindList("added");
  CHECK(abc_added && abc_added->size() == 1);
  CHECK(*(*abc_added)[0].GetDict().FindString("after") == ref_b);

  auto m_trunc = m_ab;
  m_trunc.items_truncated = true;
  base::DictValue trunc_delta = ardia::FinalizeTabSnapshot(
      &wc, m_trunc, refs_store, occluded, render, ab_gen, true, 65536);
  CHECK(!trunc_delta.FindBool("unchanged").value_or(true));
  CHECK(trunc_delta.FindBool("truncated").value_or(false));

  auto m_tight = m_ab;
  m_tight.items[1].name = "A-updated";
  base::DictValue measured = ardia::FinalizeTabSnapshot(
      &wc, m_tight, refs_store, occluded, render, ab_gen, true, 65536, false);
  const size_t full_final_bytes = base::WriteJson(measured)->size();
  const uint64_t gen_before_tight = ardia::PageDeltaCache::LatestGenOf(&wc);
  auto m_tight2 = m_ab;
  m_tight2.items[1].name = "A-updated";
  base::DictValue over_final = ardia::FinalizeTabSnapshot(
      &wc, m_tight2, refs_store, occluded, render, ab_gen, true,
      full_final_bytes - 5, false);
  CHECK(over_final.FindBool("fullRequired").value_or(false));
  CHECK(*over_final.FindString("reason") == "oversized");
  CHECK(ardia::PageDeltaCache::LatestGenOf(&wc) == gen_before_tight);

  auto m_g1 = MakeModel(
      "MAIN-A",
      {MakeItem(31, 0, "button", "MoveMe", gfx::RectF(10, 10, 80, 30))});
  base::DictValue g1_res = ardia::FinalizeTabSnapshot(
      &wc, m_g1, refs_store, occluded, render, std::nullopt, false, 65536);
  const uint64_t g1 =
      static_cast<uint64_t>(g1_res.FindDouble("snapshotGen").value_or(0));
  auto m_g2 = MakeModel(
      "MAIN-A",
      {MakeItem(31, 0, "button", "MoveMe", gfx::RectF(100, 10, 80, 30))});
  base::DictValue g2_res = ardia::FinalizeTabSnapshot(
      &wc, m_g2, refs_store, occluded, render, g1, true, 65536);
  CHECK(!g2_res.FindBool("unchanged").value_or(true));
  auto latest_g2 = ardia::PageDeltaCache::LatestVisibleInteractiveOf(&wc);
  CHECK(latest_g2.size() == 1 && latest_g2[0].box.x() == 100.0f);
  base::DictValue back_to_g1 = ardia::FinalizeTabSnapshot(
      &wc, m_g1, refs_store, occluded, render, g1, true, 65536);
  CHECK(back_to_g1.FindBool("unchanged").value_or(false));
  CHECK(static_cast<uint64_t>(back_to_g1.FindDouble("snapshotGen").value_or(0)) == g1);
  auto latest_back = ardia::PageDeltaCache::LatestVisibleInteractiveOf(&wc);
  CHECK(latest_back.size() == 1 && latest_back[0].box.x() == 10.0f);

  const uint64_t g2 =
      static_cast<uint64_t>(g2_res.FindDouble("snapshotGen").value_or(0));
  base::DictValue implicit_after_unchanged = ardia::FinalizeTabSnapshot(
      &wc, m_g1, refs_store, occluded, render, std::nullopt, true, 65536);
  CHECK(!implicit_after_unchanged.FindBool("fullRequired").value_or(true));
  CHECK(static_cast<uint64_t>(
            implicit_after_unchanged.FindDouble("sinceGen").value_or(0)) == g2);
  const uint64_t g3 = static_cast<uint64_t>(
      implicit_after_unchanged.FindDouble("snapshotGen").value_or(0));
  CHECK(g3 > g2);

  ardia::SnapshotRender geom_render;
  geom_render.interactive_only = false;
  geom_render.occlusion = false;
  geom_render.max_refs = 2000;
  for (int i = 0; i < 10; ++i) {
    base::DictValue geom = ardia::FinalizeTabSnapshot(
        &wc, m_g1, refs_store, occluded, geom_render, std::nullopt, false,
        65536, true, true);
    CHECK(geom.empty());
  }
  CHECK(ardia::PageDeltaCache::LatestGenOf(&wc) == g3);
  base::DictValue after_10_shots = ardia::FinalizeTabSnapshot(
      &wc, m_g1, refs_store, occluded, render, g3, true, 65536);
  CHECK(after_10_shots.FindBool("unchanged").value_or(false));
  CHECK(!after_10_shots.FindBool("fullRequired").value_or(true));

  wc.committed_url = GURL("https://site.example/" + std::string(3000, 'a'));
  wc.title = std::u16string(500, u'\x01');
  base::DictValue bounded_fallback = ardia::FinalizeTabSnapshot(
      &wc, m_g1, refs_store, occluded, render, 999999, true, 4096, false);
  CHECK(bounded_fallback.FindBool("fullRequired").value_or(false));
  auto fallback_json = base::WriteJson(bounded_fallback);
  CHECK(fallback_json.has_value() && fallback_json->size() <= 4096);
}

}

int main() {
  TestNormalizeRefAndRefStoreNavEpoch();
  TestPageDeltaHistoryDiffsAndFallbacks();
  TestPageDeltaCacheAndFinalizeTabSnapshot();
  std::puts("track b page delta scenarios passed");
  return 0;
}
