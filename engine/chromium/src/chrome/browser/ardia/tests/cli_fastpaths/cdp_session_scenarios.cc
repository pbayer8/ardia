#include <cstdlib>
#include <iostream>
#include <map>
#include <string>
#include <string_view>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/web_contents.h"
#include "url/gurl.h"

namespace ardia {

bool CliRefusedUrl(const GURL& url) {
  return url.SchemeIs("chrome") || url.SchemeIs("chrome-untrusted") ||
         url.SchemeIs("devtools") || url.SchemeIs("chrome-search");
}

bool CliPluginRefusedUrl(const GURL& url) {
  if (url.SchemeIs("blob") && url.spec().size() > 5) {
    GURL inner(url.spec().substr(5));
    return inner.SchemeIsFile() || CliPluginRefusedUrl(inner);
  }
  if (url.SchemeIs("filesystem") && url.spec().size() > 11) {
    GURL inner(url.spec().substr(11));
    return inner.SchemeIsFile() || CliPluginRefusedUrl(inner);
  }
  return CliRefusedUrl(url) || url.SchemeIs("ardia") ||
         url.SchemeIs("chrome-native") || url.SchemeIs("chrome-extension") ||
         url.SchemeIs("view-source");
}

bool CliFrameRefused(content::RenderFrameHost*) {
  return false;
}

}

namespace {

void Check(bool ok, const char* msg) {
  if (!ok) {
    std::cerr << "FAIL: " << msg << "\n";
    std::exit(1);
  }
}

void Feed(ardia::CdpSession* session,
          content::DevToolsAgentHost* host,
          std::string_view payload) {
  session->DispatchProtocolMessage(host, base::as_byte_span(payload));
}

void TestPreSinkEventPreserved() {
  content::WebContents wc;
  content::DevToolsAgentHost host;
  host.contents = &wc;
  content::DevToolsAgentHost::g_instance = &host;

  ardia::CdpAccess access;
  std::string err;
  auto session = ardia::CdpSession::Attach(&wc, access, &err);
  Check(session != nullptr && err.empty(), "pre-sink attach succeeds");

  auto* runner = base::SequencedTaskRunner::GetCurrentDefault();
  runner->Drain();

  Feed(session.get(), &host,
       "{\"method\":\"Target.attachedToTarget\",\"params\":{}}");
  Check(runner->pending_count() == 1,
        "event before SetEventSink or Send is queued for delivery");

  int early_events = 0;
  session->SetEventSink(ardia::CdpEventSink(
      [&](const std::string& method, base::DictValue, const std::string&,
          size_t, bool) {
        if (method == "Target.attachedToTarget") {
          ++early_events;
        }
      }));
  runner->Drain();
  Check(early_events == 1,
        "event arriving before SetEventSink delivers once sink is installed");

  session->SetEventSink(ardia::CdpEventSink());
  Feed(session.get(), &host,
       "{\"method\":\"Network.responseReceived\",\"params\":{}}");
  Check(runner->pending_count() == 0,
        "event after explicit sink clear drops zero-copy");
  Check(session->TakeDroppedEvents() == 0,
        "cleared-sink drop does not increment dropped_events");

  session.reset();
  runner->Drain();
  content::DevToolsAgentHost::g_instance = nullptr;
}

void TestZeroCopyDropsAndDeliveries() {
  content::WebContents wc;
  content::DevToolsAgentHost host;
  host.contents = &wc;
  content::DevToolsAgentHost::g_instance = &host;

  ardia::CdpAccess access;
  access.max_reply_bytes = 64;
  access.max_event_bytes = 64;
  std::string err;
  auto session = ardia::CdpSession::Attach(&wc, access, &err);
  Check(session != nullptr && err.empty(), "attach succeeds");

  auto* runner = base::SequencedTaskRunner::GetCurrentDefault();
  runner->Drain();

  int got_val = 0;
  session->Send("Test.ok", base::DictValue(),
                base::BindOnce([&](ardia::CdpResult r) {
                  Check(r.has_value(), "id 1 reply succeeds");
                  got_val = r->FindInt("val").value_or(0);
                }));
  Feed(session.get(), &host, "{\"id\":1,\"result\":{\"val\":42}}");
  Check(runner->pending_count() == 1, "valid pending reply posts one task");
  runner->Drain();
  Check(got_val == 42, "valid pending reply delivers value");

  Feed(session.get(), &host,
       "{\"method\":\"Network.responseReceived\",\"params\":{\"x\":1}}");
  Check(runner->pending_count() == 0,
        "event after Send without sink posts zero tasks");
  Check(session->TakeDroppedEvents() == 0,
        "event without event_sink does not increment dropped_events");

  Feed(session.get(), &host, "{\"id\":999,\"result\":{\"stale\":true}}");
  Check(runner->pending_count() == 0, "stale reply id posts zero tasks");

  std::string huge_stale = "{\"id\":888,\"result\":{\"pad\":\"" +
                           std::string(200, 'a') + "\"}}";
  Feed(session.get(), &host, huge_stale);
  Check(runner->pending_count() == 0,
        "oversized stale reply id posts zero tasks");

  std::string refused_err;
  session->Send("Test.big", base::DictValue(),
                base::BindOnce([&](ardia::CdpResult r) {
                  Check(!r.has_value(), "oversized pending reply fails");
                  refused_err = r.error();
                }),
                {}, std::nullopt);
  std::string huge_valid = "{\"id\":2 ,\"result\":{\"pad\":\"" +
                           std::string(200, 'b') + "\"}}";
  Feed(session.get(), &host, huge_valid);
  Check(runner->pending_count() == 1,
        "oversized pending reply with whitespace after id posts RefuseReply");
  runner->Drain();
  Check(refused_err.find("over the most a socket line carries") !=
            std::string::npos,
        "RefuseReply returns size error even with whitespace after id");

  bool spaced_ok = false;
  session->Send("Test.spaced", base::DictValue(),
                base::BindOnce([&](ardia::CdpResult r) {
                  Check(r.has_value(), "spaced id reply succeeds");
                  spaced_ok = r->FindBool("ok").value_or(false);
                }),
                {}, std::nullopt);
  Feed(session.get(), &host, "{\"id\": 3,\"result\":{\"ok\":true}}");
  Check(runner->pending_count() == 1, "spaced id reply posts Deliver");
  runner->Drain();
  Check(spaced_ok, "spaced id reply delivers value");

  std::string leading_space_err;
  session->Send("Test.spacedBig", base::DictValue(),
                base::BindOnce([&](ardia::CdpResult r) {
                  Check(!r.has_value(), "oversized spaced id reply fails");
                  leading_space_err = r.error();
                }),
                {}, std::nullopt);
  std::string huge_spaced = "{\"id\": 4 ,\"result\":{\"pad\":\"" +
                            std::string(200, 'c') + "\"}}";
  Feed(session.get(), &host, huge_spaced);
  Check(runner->pending_count() == 1,
        "oversized leading-space id reply posts RefuseReply");
  runner->Drain();
  Check(leading_space_err.find("over the most a socket line carries") !=
            std::string::npos,
        "RefuseReply catches oversized reply with leading space before id");

  int events_seen = 0;
  std::string last_method;
  std::string last_session;
  size_t last_bytes = 0;
  session->SetEventSink(ardia::CdpEventSink(
      [&](const std::string& method, base::DictValue,
          const std::string& session_id, size_t bytes, bool) {
        ++events_seen;
        last_method = method;
        last_session = session_id;
        last_bytes = bytes;
      }));

  Feed(session.get(), &host,
       "{\"method\":\"Page.load\",\"params\":{},\"sessionId\":\"s1\"}");
  Check(runner->pending_count() == 1, "subscribed event posts Deliver");
  runner->Drain();
  Check(events_seen == 1 && last_method == "Page.load" && last_session == "s1",
        "subscribed event delivers method and session");

  std::string huge_event = "{\"method\":\"DOM.huge\",\"params\":{\"p\":\"" +
                           std::string(120, 'z') +
                           "\"},\"sessionId\":\"s2\"}";
  Feed(session.get(), &host, huge_event);
  Check(runner->pending_count() == 1, "oversized event posts DeliverCut");
  runner->Drain();
  Check(events_seen == 2 && last_method == "DOM.huge" && last_session == "s2" &&
            last_bytes == huge_event.size(),
        "oversized event delivers truncated metadata");

  for (int i = 0; i < 4005; ++i) {
    Feed(session.get(), &host, "{\"method\":\"Page.tick\",\"params\":{}}");
  }
  Check(session->TakeDroppedEvents() == 5,
        "event queue caps at 4000 and counts drops");
  runner->Drain();
  Check(events_seen == 4002, "all 4000 queued events deliver on drain");

  session.reset();
  runner->Drain();
  content::DevToolsAgentHost::g_instance = nullptr;
}

std::string Padded(const std::string& head, size_t pad, const std::string& tail) {
  return head + std::string(pad, 'q') + tail;
}

void TestAggregateQueuedBudget() {
  content::WebContents wc;
  content::DevToolsAgentHost host;
  host.contents = &wc;
  content::DevToolsAgentHost::g_instance = &host;

  ardia::CdpAccess access;
  access.max_reply_bytes = 1024;
  access.max_event_bytes = 1024;
  access.max_queued_bytes = 100;
  std::string err;
  auto session = ardia::CdpSession::Attach(&wc, access, &err);
  Check(session != nullptr, "budget attach succeeds");
  auto* runner = base::SequencedTaskRunner::GetCurrentDefault();
  runner->Drain();

  std::map<int, ardia::CdpResult> results;
  for (int i = 1; i <= 3; ++i) {
    session->Send("Test.read", base::DictValue(),
                  base::BindOnce([&results, i](ardia::CdpResult r) {
                    results.emplace(i, std::move(r));
                  }),
                  {}, std::nullopt);
  }
  const std::string first = Padded("{\"id\":1,\"result\":{\"pad\":\"", 40, "\"}}");
  const std::string second = Padded("{\"id\":2,\"result\":{\"pad\":\"", 40, "\"}}");
  const std::string third = Padded("{\"id\":3,\"result\":{\"pad\":\"", 40, "\"}}");
  Check(first.size() <= 100 && first.size() * 2 > 100,
        "two replies together are over the budget");

  Feed(session.get(), &host, first);
  Check(session->queued_bytes() == first.size(),
        "a queued reply counts against the budget before it is read");
  Feed(session.get(), &host, second);
  Check(session->queued_bytes() == first.size(),
        "a reply over the budget is refused before it is copied");
  Check(runner->pending_count() == 2, "the refusal is posted, not run inline");
  runner->Drain();
  Check(session->queued_bytes() == 0, "reading a reply releases its bytes");
  Check(results.count(1) && results.at(1).has_value(),
        "the reply inside the budget is delivered");
  Check(results.count(2) && !results.at(2).has_value() &&
            results.at(2).error().find("would go over 100 bytes") !=
                std::string::npos,
        "the reply over the budget fails with an explicit error");

  Feed(session.get(), &host, third);
  runner->Drain();
  Check(results.count(3) && results.at(3).has_value(),
        "the budget frees up once queued replies are read");

  int events = 0;
  size_t cut_bytes = 0;
  bool cut_empty = false;
  session->SetEventSink(ardia::CdpEventSink(
      [&](const std::string& method, base::DictValue params,
          const std::string&, size_t bytes, bool cut) {
        ++events;
        if (method == "DOM.second") {
          cut_bytes = bytes;
          cut_empty = cut && params.size() == 0;
        }
      }));
  const std::string event_one =
      Padded("{\"method\":\"DOM.first\",\"params\":{\"p\":\"", 40, "\"}}");
  const std::string event_two =
      Padded("{\"method\":\"DOM.second\",\"params\":{\"p\":\"", 40, "\"}}");
  Feed(session.get(), &host, event_one);
  Feed(session.get(), &host, event_two);
  Check(session->queued_bytes() == event_one.size(),
        "an event over the budget is not copied");
  runner->Drain();
  Check(events == 2 && cut_empty && cut_bytes == event_two.size(),
        "an event over the budget arrives cut, with its size, so the reader "
        "knows it lost data");
  Check(session->queued_bytes() == 0, "delivered events release the budget");

  const std::string nameless =
      "{\"method\":\"" + std::string(2000, 'n');
  Feed(session.get(), &host, nameless);
  runner->Drain();
  Check(events == 2, "a cut event with no readable method reaches no sink");
  Check(session->TakeDroppedEvents() == 1,
        "a cut event with no readable method counts as dropped");

  session.reset();
  runner->Drain();
  Check(host.ref_count == 0, "the session lets go of its DevTools host");
  content::DevToolsAgentHost::g_instance = nullptr;
}

void TestPluginCdpAttachmentRefusesPrivilegedUrls() {
  content::WebContents wc;
  content::DevToolsAgentHost host;
  host.contents = &wc;
  content::DevToolsAgentHost::g_instance = &host;

  ardia::CdpAccess access;
  access.allow_file_pages = false;
  std::string err;
  auto session = ardia::CdpSession::Attach(&wc, access, &err);
  Check(session != nullptr && err.empty(), "plugin cdp session attaches");

  Check(session->MayAttachToURL(GURL("https://example.com/"), false),
        "allows normal https url");
  Check(session->MayAttachToURL(GURL("data:text/html,hello"), false),
        "allows embedded data document");
  Check(session->MayAttachToURL(GURL("blob:https://example.com/1234"), false),
        "allows web blob document");
  Check(!session->MayAttachToURL(
            GURL("blob:chrome-extension://abcdefghijklmnopabcdefghijklmnop/1"),
            false),
        "refuses extension blob document");
  Check(!session->MayAttachToURL(
            GURL("chrome-extension://abcdefghijklmnopabcdefghijklmnop/bg.html"),
            false),
        "refuses chrome-extension url for plugin sessions");
  Check(!session->MayAttachToURL(GURL("ardia://settings"), false),
        "refuses ardia url for plugin sessions");
  Check(!session->MayAttachToURL(GURL("file:///etc/passwd"), false),
        "refuses file url for plugin sessions");

  content::RenderFrameHost ext_frame;
  ext_frame.url =
      GURL("chrome-extension://abcdefghijklmnopabcdefghijklmnop/bg.html");
  Check(!session->MayAttachToRenderFrameHost(&ext_frame),
        "refuses chrome-extension child frame for plugin sessions");
  content::RenderFrameHost ardia_frame;
  ardia_frame.url = GURL("ardia://settings");
  Check(!session->MayAttachToRenderFrameHost(&ardia_frame),
        "refuses ardia frame for plugin sessions");
  content::RenderFrameHost web_frame;
  web_frame.url = GURL("https://example.com/");
  Check(session->MayAttachToRenderFrameHost(&web_frame),
        "allows https frame for plugin sessions");

  session.reset();
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  content::DevToolsAgentHost::g_instance = nullptr;
}

}

int main() {
  TestPreSinkEventPreserved();
  TestZeroCopyDropsAndDeliveries();
  TestAggregateQueuedBudget();
  TestPluginCdpAttachmentRefusesPrivilegedUrls();
  std::cout << "cdp session fastpaths passed\n";
  return 0;
}
