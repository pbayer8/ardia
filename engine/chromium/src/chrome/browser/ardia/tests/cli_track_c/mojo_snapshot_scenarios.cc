// Copyright 2026 Ardia. Apache-2.0.

#include <cassert>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"
#include "chrome/browser/ardia/ac_cli_hit_probe.h"
#include "chrome/browser/ardia/ac_cli_hit_probe_internal.h"
#include "chrome/browser/ardia/ac_cli_mojo_hit_probe.h"
#include "chrome/browser/ardia/ac_cli_mojo_snapshot.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "chrome/browser/ardia/ac_cli_page_reader.h"
#include "chrome/browser/ardia/ac_cli_page_signals.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "third_party/blink/public/mojom/widget/platform_widget.mojom.h"

namespace {

int g_cdp_sends = 0;
std::function<void(const std::string&, base::DictValue, ardia::CdpDone, const std::string&)>
    g_cdp_handler;

void DrainTasks() { base::SequencedTaskRunner::GetCurrentDefault()->Drain(); }

using blink::mojom::ArdiaFrameSnapshot;
using blink::mojom::ArdiaHitProbeResult;
using blink::mojom::ArdiaPageSnapshot;
using blink::mojom::ArdiaSnapshotAxNode;
using blink::mojom::ArdiaSnapshotDomNode;

std::unique_ptr<ArdiaSnapshotAxNode> MakeAx(int32_t id,
                                            int32_t parent,
                                            int32_t dom,
                                            const std::string& role,
                                            const std::string& name,
                                            const std::string& value,
                                            const std::string& url,
                                            std::vector<int32_t> children) {
  auto n = std::make_unique<ArdiaSnapshotAxNode>();
  n->node_id = id;
  n->parent_id = parent;
  n->backend_dom_node_id = dom;
  n->role = role;
  n->name = name;
  n->value = value;
  n->url = url;
  n->child_ids = std::move(children);
  return n;
}

std::unique_ptr<ArdiaSnapshotDomNode> MakeDom(int32_t dom,
                                              gfx::RectF bounds,
                                              bool clickable,
                                              bool sensitive,
                                              const std::string& child = "") {
  auto n = std::make_unique<ArdiaSnapshotDomNode>();
  n->backend_node_id = dom;
  n->has_bounds = true;
  n->bounds = bounds;
  n->clickable = clickable;
  n->sensitive = sensitive;
  n->child_frame_token = child;
  return n;
}

}

namespace ardia {

EngineCliCounts& CliCounts() { static EngineCliCounts c; return c; }
bool CliFrameRefused(content::RenderFrameHost*) { return false; }
bool CliAnyFrameRefused(content::WebContents*) { return false; }
std::optional<int32_t> GetDocumentPageScriptId(content::RenderFrameHost*) { return 77; }
uint64_t GetDocumentNavSeq(content::RenderFrameHost*) { return 42; }
CliPolicyWatch::CliPolicyWatch(content::WebContents*, base::RepeatingClosure) {}
CliPolicyWatch::~CliPolicyWatch() = default;

CdpSession::CdpSession(CdpAccess access) : access_(access) {}
CdpSession::~CdpSession() = default;
std::unique_ptr<CdpSession> CdpSession::Attach(content::WebContents*, CdpAccess a, std::string*) {
  return std::unique_ptr<CdpSession>(new CdpSession(a));
}
void CdpSession::Send(std::string_view m, base::DictValue p, CdpDone done,
                      std::string_view s, std::optional<base::TimeDelta>) {
  ++g_cdp_sends;
  if (g_cdp_handler) g_cdp_handler(std::string(m), std::move(p), std::move(done), std::string(s));
  else std::move(done).Run(base::unexpected("unexpected cdp: " + std::string(m)));
}
void CdpSession::DispatchProtocolMessage(content::DevToolsAgentHost*, base::span<const uint8_t>) {}
void CdpSession::AgentHostClosed(content::DevToolsAgentHost*) {}
bool CdpSession::MayAttachToURL(const GURL&, bool) { return true; }
bool CdpSession::MayAttachToRenderFrameHost(content::RenderFrameHost*) { return true; }
bool CdpSession::IsTrusted() { return false; }
bool CdpSession::MayReadLocalFiles() { return false; }
bool CdpSession::MayWriteLocalFiles() { return false; }

namespace cli_hit_probe_internal {
HitProbeCounts& ProbeCounts() { static HitProbeCounts c; return c; }
bool IsClickType(const std::string& t) { return t == "click" || t == "mousedown"; }
std::string Clipped(const std::string& s, size_t n) { return s.size() <= n ? s : s.substr(0, n); }
bool IsDocumentElement(const std::string& n) { return n == "HTML" || n == "BODY"; }
bool FrameInspectable(content::RenderFrameHost*) { return true; }
bool ReachableFramesInspectable(content::WebContents*) { return true; }
content::RenderFrameHost* FrameWithId(content::WebContents* wc, const std::string& id) {
  return ardia::FrameWithToken(wc, id);
}
const std::string* ObjectId(const base::DictValue& r) {
  const base::DictValue* o = r.FindDict("object");
  return o ? o->FindString("objectId") : nullptr;
}
std::optional<ProbeReply> ParseProbeReply(std::string_view) { return std::nullopt; }
std::vector<std::string> AncestorObjects(const base::DictValue&, size_t) { return {}; }
}

}

namespace {

void TestSnapshotMappingProvenanceAndHealing() {
  content::WebContents wc;
  content::RenderFrameHost main_rfh;
  main_rfh.token = "F_MAIN";
  main_rfh.url = GURL("https://example.test/");
  content::RenderFrameHost child_rfh;
  child_rfh.token = "F_CHILD";
  child_rfh.url = GURL("https://embed.test/");
  child_rfh.parent = &main_rfh;
  child_rfh.cross_process = true;
  main_rfh.children.push_back(&child_rfh);
  wc.main_frame = &main_rfh;

  content::RenderWidgetHost main_rwh, child_rwh;
  main_rfh.widget_host = &main_rwh;
  child_rfh.widget_host = &child_rwh;

  int32_t main_script_id = -1, child_script_id = -99;
  main_rwh.snapshot_handler = [&](int32_t sid, uint32_t, uint32_t, uint32_t,
                                  const std::vector<std::string>& allowed,
                                  content::RenderWidgetHost::ArdiaPageSnapshotCallback cb) {
    main_script_id = sid;
    assert(allowed.size() == 1 && allowed[0] == "F_MAIN");
    auto snap = std::make_unique<ArdiaPageSnapshot>();
    snap->viewport = gfx::SizeF(1280, 720);
    snap->viewport_ok = true;
    auto f = std::make_unique<ArdiaFrameSnapshot>();
    f->frame_token = "F_MAIN";
    f->document_url = "https://example.test/";
    f->frame_size = gfx::SizeF(1280, 720);
    f->classified = true;
    f->dom_nodes.push_back(MakeDom(10, gfx::RectF(0, 0, 1280, 720), false, false));
    f->dom_nodes.push_back(MakeDom(11, gfx::RectF(20, 30, 100, 40), true, false));
    f->dom_nodes.push_back(MakeDom(12, gfx::RectF(20, 90, 200, 32), false, true));
    auto host = MakeDom(13, gfx::RectF(40, 150, 400, 300), false, false, "F_CHILD");
    host->has_client_rect = true;
    host->client_rect = gfx::RectF(2, 2, 396, 296);
    f->dom_nodes.push_back(std::move(host));
    auto btn = MakeAx(2, 1, 11, "button", "Submit", "", "", {});
    btn->disabled = true;
    f->ax_nodes.push_back(MakeAx(1, 0, 10, "RootWebArea", "Example", "", "https://example.test/", {2, 3, 4}));
    f->ax_nodes.push_back(std::move(btn));
    f->ax_nodes.push_back(MakeAx(3, 1, 12, "textbox", "Password", "secret", "", {}));
    f->ax_nodes.push_back(MakeAx(4, 1, 13, "Iframe", "Embedded", "", "", {}));
    snap->frames.push_back(std::move(f));
    std::move(cb).Run(std::move(snap));
  };
  child_rwh.snapshot_handler = [&](int32_t sid, uint32_t, uint32_t, uint32_t,
                                   const std::vector<std::string>&,
                                   content::RenderWidgetHost::ArdiaPageSnapshotCallback cb) {
    child_script_id = sid;
    auto snap = std::make_unique<ArdiaPageSnapshot>();
    auto spoof = std::make_unique<ArdiaFrameSnapshot>();
    spoof->frame_token = "F_MAIN";
    spoof->document_url = "https://evil.test/";
    spoof->classified = true;
    snap->frames.push_back(std::move(spoof));
    auto f = std::make_unique<ArdiaFrameSnapshot>();
    f->frame_token = "F_CHILD";
    f->parent_frame_token = "F_MAIN";
    f->document_url = "https://embed.test/";
    f->frame_size = gfx::SizeF(396, 296);
    f->classified = true;
    f->dom_nodes.push_back(MakeDom(20, gfx::RectF(0, 0, 396, 296), false, false));
    f->dom_nodes.push_back(MakeDom(21, gfx::RectF(10, 10, 80, 30), true, false));
    f->ax_nodes.push_back(MakeAx(100, 0, 20, "RootWebArea", "Child", "", "https://embed.test/", {101}));
    f->ax_nodes.push_back(MakeAx(101, 100, 21, "link", "Open", "", "https://embed.test/go", {}));
    snap->frames.push_back(std::move(f));
    std::move(cb).Run(std::move(snap));
  };

  g_cdp_sends = 0;
  std::map<std::string, std::string> children = {{"F_CHILD", "sess-child-1"}};
  ardia::PageReader reader(&wc, nullptr, &children, 1.0);
  std::optional<base::expected<ardia::PageModel, std::string>> res;
  reader.Read(base::BindOnce([&](base::expected<ardia::PageModel, std::string> r) { res = std::move(r); }));
  DrainTasks();

  assert(res && res->has_value() && g_cdp_sends == 0);
  assert(main_script_id == 77 && child_script_id == -1);
  const ardia::PageModel& model = **res;
  assert(model.frames.size() == 2 && model.frames[1].session == "sess-child-1");
  assert(model.main_frame_id == "F_MAIN" && model.main_nav_seq == 42);
  const int btn = model.Find(0, 11);
  assert(btn >= 0 && model.items[btn].disabled && model.items[btn].interactive);
  const int pwd = model.Find(0, 12);
  assert(pwd >= 0 && model.items[pwd].redacted && model.items[pwd].value.empty());
  const int link = model.Find(1, 21);
  assert(link >= 0 && std::abs(model.items[link].box.x() - 52.0f) < 0.1f);

  ardia::RefStore::CreateForWebContents(&wc);
  ardia::RefStore* refs = ardia::RefStore::FromWebContents(&wc);
  std::map<int, int> occluded;
  ardia::SnapshotRender render;
  base::DictValue rendered = ardia::RenderSnapshot(model, refs, occluded, render);
  assert(*rendered.FindString("frameId") == "F_MAIN" && rendered.FindInt("mainNavSeq") == 42);
  const std::string ref = refs->RefFor(model, link);
  ardia::PageModel moved = model;
  moved.items[link].dom = 999;
  moved.by_dom.erase({1, 21});
  moved.by_dom[{1, 999}] = link;
  assert(refs->Resolve(ref, moved).rebound);
}

void TestSnapshotEdgeCasesAndHitProbeFallback() {
  content::WebContents wc;
  content::RenderFrameHost main_rfh;
  main_rfh.token = "F_MAIN";
  main_rfh.url = GURL("https://big.test/");
  wc.main_frame = &main_rfh;
  content::RenderWidgetHost main_rwh;
  main_rfh.widget_host = &main_rwh;

  main_rwh.snapshot_handler = [](int32_t, uint32_t, uint32_t, uint32_t,
                                 const std::vector<std::string>&,
                                 content::RenderWidgetHost::ArdiaPageSnapshotCallback cb) {
    auto snap = std::make_unique<ArdiaPageSnapshot>();
    snap->viewport = gfx::SizeF(800, 600);
    snap->viewport_ok = true;
    auto f = std::make_unique<ArdiaFrameSnapshot>();
    f->frame_token = "F_MAIN";
    f->document_url = "https://big.test/";
    f->dom_truncated = true;
    snap->frames.push_back(std::move(f));
    std::move(cb).Run(std::move(snap));
  };
  std::map<std::string, std::string> children;
  ardia::PageReader big_reader(&wc, nullptr, &children, 1.0);
  std::optional<base::expected<ardia::PageModel, std::string>> big_res;
  big_reader.Read(base::BindOnce([&](base::expected<ardia::PageModel, std::string> r) { big_res = std::move(r); }));
  DrainTasks();
  assert(big_res && !big_res->has_value() && big_reader.failed_permanently());

  content::RenderWidgetHost::ArdiaPageSnapshotCallback stalled_snap;
  main_rwh.snapshot_handler = [&](int32_t, uint32_t, uint32_t, uint32_t,
                                  const std::vector<std::string>&,
                                  content::RenderWidgetHost::ArdiaPageSnapshotCallback cb) {
    stalled_snap = std::move(cb);
  };
  g_cdp_sends = 0;
  g_cdp_handler = [](const std::string&, base::DictValue, ardia::CdpDone done, const std::string&) {
    std::move(done).Run(base::unexpected("cdp fallback"));
  };
  std::string err;
  auto cdp = ardia::CdpSession::Attach(&wc, ardia::CdpAccess{}, &err);
  ardia::PageReader to_reader(&wc, cdp.get(), &children, 1.0);
  std::optional<base::expected<ardia::PageModel, std::string>> to_res;
  to_reader.Read(base::BindOnce([&](base::expected<ardia::PageModel, std::string> r) { to_res = std::move(r); }));
  base::OneShotTimer::FireAll();
  DrainTasks();
  assert(g_cdp_sends > 0 && to_res && !to_res->has_value());
  base::OneShotTimer::ClearAll();

  content::RenderFrameHost remote_rfh;
  remote_rfh.token = "F_REMOTE";
  remote_rfh.url = GURL("https://remote.test/");
  remote_rfh.parent = &main_rfh;
  remote_rfh.cross_process = true;
  main_rfh.children.push_back(&remote_rfh);

  main_rwh.hit_probe_handler = [](double, double, int32_t, bool, int32_t,
                                  content::RenderWidgetHost::ArdiaHitProbeCallback cb) {
    auto res = std::make_unique<ArdiaHitProbeResult>();
    res->ok = true;
    res->hit_backend_node_id = 300;
    res->hit_frame_id = "F_MAIN";
    res->hit_node_name = "IFRAME";
    res->owned_frame_id = "F_REMOTE";
    std::move(cb).Run(std::move(res));
  };
  std::optional<base::expected<base::DictValue, std::string>> remote_reply;
  auto cancel = ardia::StartHitProbe(
      &wc, 50.0, 60.0, 999,
      base::BindOnce([&](base::expected<base::DictValue, std::string> r) { remote_reply = std::move(r); }));
  DrainTasks();
  assert(remote_reply && remote_reply->has_value());
  assert(*(*remote_reply)->FindDict("remoteFrame")->FindString("frameId") == "F_REMOTE");

  content::DevToolsAgentHost host;
  host.contents = &wc;
  content::DevToolsAgentHost::g_instance = &host;
  int raw_cdp = 0;
  host.on_message = [&](content::DevToolsAgentHostClient*, std::string_view) { ++raw_cdp; };
  content::RenderWidgetHost::ArdiaHitProbeCallback stalled_hit;
  main_rwh.hit_probe_handler = [&](double, double, int32_t, bool, int32_t,
                                   content::RenderWidgetHost::ArdiaHitProbeCallback cb) {
    stalled_hit = std::move(cb);
  };
  auto cancel_fb = ardia::StartHitProbe(
      &wc, 10.0, 20.0, std::nullopt,
      base::BindOnce([](base::expected<base::DictValue, std::string>) {}));
  base::OneShotTimer::FireAll();
  DrainTasks();
  assert(raw_cdp == 1);
  cancel_fb.RunAndReset();
  DrainTasks();
  base::OneShotTimer::ClearAll();
  content::DevToolsAgentHost::g_instance = nullptr;
}

}

int main() {
  TestSnapshotMappingProvenanceAndHealing();
  TestSnapshotEdgeCasesAndHitProbeFallback();
  std::cout << "track c mojo snapshot scenarios passed\n";
  return 0;
}
