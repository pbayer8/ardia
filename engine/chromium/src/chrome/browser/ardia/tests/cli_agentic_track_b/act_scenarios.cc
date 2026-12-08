#include <cstdio>
#include <cstdlib>
#include <functional>
#include <memory>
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
#include "base/functional/callback_helpers.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "build/build_config.h"
#include "chrome/browser/ardia/ac_cli_act.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"
#include "chrome/browser/ardia/ac_cli_console_ring.h"
#include "chrome/browser/ardia/ac_cli_network_ring.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "chrome/browser/ardia/ac_cli_settle_internal.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "cli_policy_shim.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "net/base/net_errors.h"
#include "third_party/blink/public/mojom/devtools/console_message.mojom.h"
#include "third_party/blink/public/mojom/loader/resource_load_info.mojom.h"

namespace ardia {

struct FakeActEnv {
  FakeActCdp cdp;
  std::function<void(TabOpArgs, TabOpDone)> on_tab_op;
  std::function<void(SettleArgs, SettleDone)> on_settle_op;
  int settle_cancelled = 0;
  int tab_op_cancelled = 0;
};

static FakeActEnv* g_env = nullptr;

bool ValidScreenshotRef(std::string_view ref) {
  std::string norm = NormalizeRef(ref);
  if (norm.size() < 2 || norm[0] != 'e' || norm[1] == '0') return false;
  for (size_t i = 1; i < norm.size(); ++i) {
    if (norm[i] < '0' || norm[i] > '9') return false;
  }
  return true;
}

base::ScopedClosureRunner StartTabOpCallback(content::WebContents*,
                                             TabOpArgs args,
                                             TabOpDone done) {
  auto pending = std::make_shared<TabOpDone>(std::move(done));
  TabOpDone wrapped = base::BindOnce(
      [](std::shared_ptr<TabOpDone> slot,
         base::expected<base::DictValue, std::string> out) {
        if (*slot) std::move(*slot).Run(std::move(out));
      },
      pending);
  if (g_env && g_env->on_tab_op) {
    g_env->on_tab_op(std::move(args), std::move(wrapped));
  }
  return base::ScopedClosureRunner(base::BindOnce(
      [](std::shared_ptr<TabOpDone> slot) {
        if (g_env) ++g_env->tab_op_cancelled;
        if (*slot) std::move(*slot).Run(base::unexpected(std::string("cancelled")));
      },
      pending));
}

base::ScopedClosureRunner StartSettleOpCallback(content::WebContents*,
                                                SettleArgs args,
                                                SettleDone done) {
  if (g_env && g_env->on_settle_op) {
    g_env->on_settle_op(std::move(args), std::move(done));
  }
  return base::ScopedClosureRunner(base::BindOnce([]() {
    if (g_env) ++g_env->settle_cancelled;
  }));
}

}

namespace {

void DrainCdpOk(ardia::FakeActEnv& env,
                std::vector<std::string>* methods = nullptr) {
  while (!env.cdp.sent.empty()) {
    auto call = std::move(env.cdp.sent.front());
    env.cdp.sent.erase(env.cdp.sent.begin());
    if (methods) methods->push_back(call.method);
    std::move(call.done).Run(base::DictValue());
  }
}

void TestArgsAndMacClearKeys() {
  std::string err;
  auto click = ardia::ActArgsFromDict(
      base::DictValue().Set("action", "click").Set("ref", "@e7"), &err);
  CHECK(click.has_value() && click->action == ardia::ActAction::kClick &&
        click->ref == "e7");

  CHECK(!ardia::ActArgsFromDict(
             base::DictValue().Set("action", "click").Set("ref", "e1").Set("x", 10).Set("y", 20),
             &err)
             .has_value());
  CHECK(!ardia::ActArgsFromDict(
             base::DictValue().Set("action", "type").Set("text", std::string("a\0b", 3)),
             &err)
             .has_value());
  CHECK(!ardia::ActArgsFromDict(
             base::DictValue().Set("action", "press").Set("key", "ContextMenu"),
             &err)
             .has_value());
  CHECK(!ardia::ActArgsFromDict(
             base::DictValue().Set("action", "press").Set("key", "F10").Set("modifiers", 8),
             &err)
             .has_value());
  CHECK(!ardia::ActArgsFromDict(
             base::DictValue().Set("action", "navigate").Set("url", "javascript:alert(1)"),
             &err)
             .has_value());
  CHECK(!ardia::ActArgsFromDict(
             base::DictValue()
                 .Set("action", "navigate")
                 .Set("url", "file:///etc/passwd")
                 .Set("allowFilePages", false),
             &err)
             .has_value());

  CHECK(ardia::IsSingleUnicodeCodepoint("\xC3\xA9"));
  CHECK(ardia::KeyNeedsCharEvent("\xC3\xA9", 0));
  auto char_evt = ardia::KeyEventParams("char", "\xC3\xA9", "", 0);
  CHECK(*char_evt.FindString("text") == "\xC3\xA9");

  auto clear_keys = ardia::BuildActClearKeys();
  CHECK(clear_keys.size() == 4);
  CHECK(*clear_keys[0].FindString("type") == "rawKeyDown");
  CHECK(*clear_keys[0].FindString("key") == "a");
#if BUILDFLAG(IS_MAC)
  CHECK(clear_keys[0].FindInt("modifiers").value_or(0) == 4);
  const auto* cmds = clear_keys[0].FindList("commands");
  CHECK(cmds && cmds->size() == 1 && (*cmds)[0].GetString() == "selectAll");
#else
  CHECK(clear_keys[0].FindInt("modifiers").value_or(0) == 2);
  CHECK(clear_keys[0].FindList("commands") == nullptr);
#endif
}

void TestArmedSettleFlowAndBudget() {
  base::OneShotTimer::ClearAll();
  base::TimeTicks::MockNow() = base::TimeTicks();
  ardia::FakeActEnv env;
  ardia::g_env = &env;
  ardia::ActiveFakeActCdp() = &env.cdp;

  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-1";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.committed_url = GURL("https://user:pw@shop.example/cart?page=1");
  wc.title = base::UTF8ToUTF16("Cart");
  ardia::WatchConsoleOf(&wc);
  ardia::WatchNetworkOf(&wc);
  ardia::RefStore::CreateForWebContents(&wc);

  wc.NotifyConsoleMessage(&main_rfh, blink::mojom::ConsoleMessageLevel::kError,
                          base::UTF8ToUTF16("pre-existing error"), 1,
                          base::UTF8ToUTF16("https://shop.example/app.js"));
  blink::mojom::ResourceLoadInfo pre_net;
  pre_net.final_url = GURL("https://shop.example/old-500");
  pre_net.http_status_code = 500;
  pre_net.net_error = net::OK;
  pre_net.load_timing_info.request_start = base::TimeTicks::Now();
  wc.NotifyResourceLoadComplete(&main_rfh, {1, 1}, pre_net.final_url, pre_net);

  bool settle_started_before_click = false;
  bool click_ran = false;
  base::OnceClosure on_armed;
  ardia::SettleDone settle_done;
  std::optional<base::TimeDelta> released_timeout;
  env.on_settle_op = [&](ardia::SettleArgs sargs, ardia::SettleDone done) {
    CHECK(!click_ran);
    settle_started_before_click = true;
    CHECK(sargs.release_out != nullptr);
    on_armed = std::move(sargs.on_armed);
    settle_done = std::move(done);
    *sargs.release_out = base::BindOnce(
        [](std::optional<base::TimeDelta>* out, base::TimeDelta t) { *out = t; },
        &released_timeout);
  };
  env.on_tab_op = [&](ardia::TabOpArgs args, ardia::TabOpDone done) {
    if (args.kind == ardia::TabOpKind::kClick) {
      click_ran = true;
      base::TimeTicks::MockNow() =
          base::TimeTicks::MockNow() + base::Seconds(10);
      wc.NotifyConsoleMessage(&main_rfh, blink::mojom::ConsoleMessageLevel::kError,
                              base::UTF8ToUTF16("post-click error"), 9,
                              base::UTF8ToUTF16("https://shop.example/app.js"));
      blink::mojom::ResourceLoadInfo post_net;
      post_net.final_url = GURL("https://shop.example/checkout?secret=1");
      post_net.http_status_code = 502;
      post_net.net_error = net::OK;
      post_net.load_timing_info.request_start = base::TimeTicks::Now();
      wc.NotifyResourceLoadComplete(&main_rfh, {1, 2}, post_net.final_url, post_net);
      std::move(done).Run(base::DictValue().Set("clicked", true).Set("ref", "e1"));
    } else if (args.kind == ardia::TabOpKind::kPageDelta) {
      std::move(done).Run(base::DictValue()
                              .Set("snapshotGen", 2.0)
                              .Set("frameId", "MAIN-1")
                              .Set("mainNavSeq", 1.0)
                              .Set("unchanged", false)
                              .Set("fullRequired", false));
    }
  };

  ardia::ActArgs args;
  args.action = ardia::ActAction::kClick;
  args.ref = "e1";
  args.settle_args.timeout = base::Seconds(60);
  std::optional<base::DictValue> result;
  auto cancel = ardia::StartActOpCallback(
      &wc, std::move(args),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &result));

  CHECK(settle_started_before_click);
  CHECK(!click_ran);
  DrainCdpOk(env);
  CHECK(!click_ran);
  std::move(on_armed).Run();
  CHECK(click_ran);
  CHECK(released_timeout.has_value());
  CHECK(*released_timeout <= base::Seconds(53));
  std::move(settle_done).Run(base::DictValue().Set("settled", true));
  CHECK(main_rfh.widget.redraw_callbacks.size() == 1);
  auto redraw = std::move(main_rfh.widget.redraw_callbacks.back());
  main_rfh.widget.redraw_callbacks.pop_back();
  std::move(redraw).Run(true);

  CHECK(result.has_value());
  CHECK(result->FindBool("ok").value_or(false));
  CHECK(result->FindBool("inputDelivered").value_or(false));
  CHECK(result->FindBool("presented").value_or(false));
  CHECK(result->FindDict("consoleDelta")->FindList("entries")->size() == 1);
  CHECK(result->FindDict("networkDelta")->FindList("entries")->size() == 1);
  CHECK(result->FindDict("pageDelta")->FindDouble("snapshotGen").value_or(0) == 2.0);
  cancel.Release();
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  base::OneShotTimer::ClearAll();
  ardia::ActiveFakeActCdp() = nullptr;
  ardia::g_env = nullptr;
}

void TestInputStagesDialogsAndFailures() {
  base::OneShotTimer::ClearAll();
  ardia::FakeActEnv env;
  ardia::g_env = &env;
  ardia::ActiveFakeActCdp() = &env.cdp;

  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-2";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  wc.committed_url = GURL("https://app.example/form");
  ardia::WatchConsoleOf(&wc);
  ardia::WatchNetworkOf(&wc);
  ardia::RefStore::CreateForWebContents(&wc);

  auto arm_sync = [&]() {
    env.on_settle_op = [](ardia::SettleArgs sargs, ardia::SettleDone) {
      if (sargs.release_out) {
        *sargs.release_out = base::BindOnce([](base::TimeDelta) {});
      }
      if (sargs.on_armed) std::move(sargs.on_armed).Run();
    };
  };

  arm_sync();
  env.on_tab_op = [&](ardia::TabOpArgs args, ardia::TabOpDone done) {
    if (args.kind == ardia::TabOpKind::kClick) {
      std::move(done).Run(base::unexpected("ref e9 is stale"));
    } else if (args.kind == ardia::TabOpKind::kPageDelta) {
      std::move(done).Run(base::DictValue().Set("unchanged", true).Set("fullRequired", false));
    }
  };
  ardia::ActArgs stale_click;
  stale_click.action = ardia::ActAction::kClick;
  stale_click.ref = "e9";
  std::optional<base::DictValue> stale_out;
  auto c1 = ardia::StartActOpCallback(
      &wc, std::move(stale_click),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &stale_out));
  DrainCdpOk(env);
  CHECK(stale_out.has_value());
  CHECK(!stale_out->FindBool("ok").value_or(true));
  CHECK(!stale_out->FindBool("inputDelivered").value_or(true));
  CHECK(env.settle_cancelled >= 1);
  c1.Release();

  env.on_tab_op = [&](ardia::TabOpArgs args, ardia::TabOpDone) {
    if (args.kind == ardia::TabOpKind::kClick) {
      CHECK(args.on_input_dispatched);
      args.on_input_dispatched.Run(false);
    }
  };
  ardia::ActArgs dbl_args;
  dbl_args.action = ardia::ActAction::kClick;
  dbl_args.ref = "e1";
  dbl_args.click_count = 2;
  std::optional<base::DictValue> dbl_out;
  auto c2 = ardia::StartActOpCallback(
      &wc, std::move(dbl_args),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &dbl_out));
  DrainCdpOk(env);
  env.cdp.event_sink.Run("Page.javascriptDialogOpening",
                         base::DictValue().Set("type", "alert").Set("message", "First press"),
                         "", 0, false);
  CHECK(dbl_out.has_value());
  CHECK(!dbl_out->FindBool("ok").value_or(true));
  CHECK(dbl_out->FindBool("inputDelivered").value_or(false));
  CHECK(*dbl_out->FindDict("details")->FindString("reason") == "interrupted by dialog");
  c2.Release();

  env.on_tab_op = [&](ardia::TabOpArgs args, ardia::TabOpDone) {
    if (args.kind == ardia::TabOpKind::kClick) {
      args.on_input_dispatched.Run(false);
      args.on_input_dispatched.Run(true);
    }
  };
  ardia::ActArgs final_click_args;
  final_click_args.action = ardia::ActAction::kClick;
  final_click_args.ref = "e1";
  std::optional<base::DictValue> final_click_out;
  auto c3 = ardia::StartActOpCallback(
      &wc, std::move(final_click_args),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &final_click_out));
  DrainCdpOk(env);
  env.cdp.event_sink.Run("Page.javascriptDialogOpening",
                         base::DictValue().Set("type", "confirm").Set("message", "Confirm?"),
                         "", 0, false);
  CHECK(final_click_out.has_value());
  CHECK(final_click_out->FindBool("ok").value_or(false));
  CHECK(final_click_out->FindBool("inputDelivered").value_or(false));
  c3.Release();

  ardia::ActArgs submit_args;
  submit_args.action = ardia::ActAction::kType;
  submit_args.text = "hello";
  submit_args.submit = true;
  submit_args.settle = false;
  std::optional<base::DictValue> submit_out;
  auto c4 = ardia::StartActOpCallback(
      &wc, std::move(submit_args),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &submit_out));
  CHECK(env.cdp.sent.size() == 1 && env.cdp.sent[0].method == "Page.enable");
  auto page_en = std::move(env.cdp.sent[0]);
  env.cdp.sent.clear();
  std::move(page_en.done).Run(base::DictValue());
  CHECK(env.cdp.sent.size() == 1 && env.cdp.sent[0].method == "Input.insertText");
  auto ins = std::move(env.cdp.sent[0]);
  env.cdp.sent.clear();
  std::move(ins.done).Run(base::DictValue());
  CHECK(env.cdp.sent.size() == 1 && env.cdp.sent[0].method == "Input.dispatchKeyEvent");
  CHECK(*env.cdp.sent[0].params.FindString("type") == "rawKeyDown");
  env.cdp.event_sink.Run("Page.javascriptDialogOpening",
                         base::DictValue().Set("type", "alert").Set("message", "Keydown dialog"),
                         "", 0, false);
  CHECK(submit_out.has_value());
  CHECK(!submit_out->FindBool("ok").value_or(true));
  CHECK(submit_out->FindBool("inputDelivered").value_or(false));
  CHECK(*submit_out->FindDict("details")->FindString("reason") == "interrupted by dialog");
  env.cdp.sent.clear();
  c4.Release();

  ardia::ActArgs nav_fail;
  nav_fail.action = ardia::ActAction::kNavigate;
  nav_fail.url = "https://bad.example/";
  nav_fail.settle = false;
  nav_fail.observe_page = false;
  std::optional<base::DictValue> nav_out;
  auto c5 = ardia::StartActOpCallback(
      &wc, std::move(nav_fail),
      base::BindOnce([](std::optional<base::DictValue>* out,
                        base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *out = std::move(*res);
      }, &nav_out));
  auto en2 = std::move(env.cdp.sent[0]);
  env.cdp.sent.clear();
  std::move(en2.done).Run(base::DictValue());
  CHECK(env.cdp.sent.size() == 1 && env.cdp.sent[0].method == "Page.navigate");
  auto nav_call = std::move(env.cdp.sent[0]);
  env.cdp.sent.clear();
  std::move(nav_call.done).Run(base::DictValue().Set("errorText", "net::ERR_NAME_NOT_RESOLVED"));
  CHECK(nav_out.has_value());
  CHECK(!nav_out->FindBool("ok").value_or(true));
  CHECK(!nav_out->FindBool("inputDelivered").value_or(true));
  c5.Release();

  ardia::g_shim_refused_frame = &main_rfh;
  auto dlg = ardia::ParseActDialog(
      &wc, base::DictValue().Set("type", "alert").Set("message", "secret"));
  CHECK(dlg.type == "alert" && dlg.message.empty());
  ardia::g_shim_refused_frame = nullptr;

  ardia::ActCursors cursors;
  cursors.before_url = "https://a.example/1";
  cursors.before_main_nav_seq = 1;
  base::DictValue huge_delta;
  huge_delta.Set("snapshotGen", 5.0);
  huge_delta.Set("frameId", "MAIN-2");
  huge_delta.Set("mainNavSeq", 2.0);
  huge_delta.Set("text", std::string(950 * 1024, 'x'));
  base::DictValue bounded = ardia::AssembleActReply(
      ardia::ActAction::kNavigate, true, true, true, cursors,
      "https://a.example/2", "Page 2", 2, std::nullopt, std::nullopt,
      std::nullopt, base::DictValue(), base::DictValue(), std::move(huge_delta),
      true);
  CHECK(bounded.FindBool("navigated").value_or(false));
  CHECK(bounded.FindDict("pageDelta")->FindBool("fullRequired").value_or(false));

  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  base::OneShotTimer::ClearAll();
  ardia::ActiveFakeActCdp() = nullptr;
  ardia::g_env = nullptr;
}

}

int main() {
  TestArgsAndMacClearKeys();
  TestArmedSettleFlowAndBudget();
  TestInputStagesDialogsAndFailures();
  std::puts("track b act scenarios passed");
  return 0;
}
