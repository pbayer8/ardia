// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_ACT_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_ACT_H_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <optional>
#include <string>
#include <string_view>

#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_console_ring.h"
#include "chrome/browser/ardia/ac_cli_network_ring.h"
#include "chrome/browser/ardia/ac_cli_settle_internal.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "ui/gfx/geometry/point_f.h"

class GURL;

namespace content {
class WebContents;
}

namespace ardia {

inline constexpr size_t kMaxActTextBytes = 4096;
inline constexpr size_t kMaxActKeyBytes = 32;
inline constexpr size_t kMaxActReplyBytes = 900 * 1024;
inline constexpr size_t kDefaultActDeltaLimit = 50;

enum class ActAction {
  kClick,
  kType,
  kPress,
  kNavigate,
};

struct ActArgs {
  ActAction action = ActAction::kClick;
  std::string owner;
  std::string ref;
  std::optional<gfx::PointF> point;
  bool force = false;
  std::string button = "left";
  int click_count = 1;
  int modifiers = 0;
  std::string text;
  bool clear = false;
  bool submit = false;
  std::string key;
  std::string code;
  std::string url;
  bool settle = true;
  SettleArgs settle_args;
  bool observe_page = true;
  std::optional<uint64_t> since_gen;
  size_t max_refs = 400;
  size_t max_text = 64 * 1024;
  bool interactive_only = false;
  bool whole_page = false;
  bool occlusion = false;
  size_t console_limit = kDefaultActDeltaLimit;
  size_t network_limit = kDefaultActDeltaLimit;
  size_t max_delta_bytes = 128 * 1024;
  bool allow_file_pages = true;
};

struct ActCursors {
  std::string before_url;
  uint64_t before_main_nav_seq = 1;
  ConsoleRingCursor console_cursor;
  NetworkRingCursor network_cursor;
  std::optional<uint64_t> page_since_gen;
};

struct ActDialog {
  std::string type;
  std::string message;
  std::string url;
  std::string default_prompt;
};

using ActDone =
    base::OnceCallback<void(base::expected<base::DictValue, std::string>)>;

const char* ActActionName(ActAction action);

bool IsSingleUnicodeCodepoint(std::string_view text);

bool KeyNeedsCharEvent(std::string_view key, int modifiers);

std::optional<std::string> FocusedFrameRefusal(content::WebContents* contents,
                                               bool allow_file_pages);

bool DialogFrameRefused(content::WebContents* contents,
                        const std::string* frame_id);

ActCursors CaptureActCursors(content::WebContents* contents,
                             const ActArgs& args);

ActDialog ParseActDialog(content::WebContents* contents,
                         const base::DictValue& params);

TabOpArgs BuildActClickArgs(
    const ActArgs& args,
    bool final_action,
    base::RepeatingCallback<void(bool)> on_input_dispatched = {});

TabOpArgs BuildActPageDeltaArgs(const ActArgs& args, const ActCursors& cursors);

std::deque<base::DictValue> BuildActClearKeys();

std::deque<base::DictValue> BuildActPressKeys(std::string_view key,
                                              std::string_view code,
                                              int modifiers);

base::expected<base::DictValue, std::string> BuildFinalActOutcome(
    content::WebContents* contents,
    const ActArgs& args,
    const ActCursors& cursors,
    bool ok,
    bool input_delivered,
    bool presented,
    std::optional<base::DictValue> action_details,
    std::optional<base::DictValue> settle_summary,
    std::optional<ActDialog> js_dialog,
    std::optional<base::DictValue> page_delta);

bool ValidActNavigateUrl(const GURL& url, bool allow_file_pages);

std::optional<ActArgs> ActArgsFromDict(const base::DictValue& args,
                                       std::string* error);

base::DictValue KeyEventParams(std::string_view type,
                               std::string_view key,
                               std::string_view code,
                               int modifiers);

base::DictValue AssembleActReply(ActAction action,
                                 bool ok,
                                 bool input_delivered,
                                 bool presented,
                                 const ActCursors& cursors,
                                 const std::string& after_url,
                                 const std::string& after_title,
                                 uint64_t after_main_nav_seq,
                                 std::optional<base::DictValue> action_details,
                                 std::optional<base::DictValue> settle_summary,
                                 std::optional<ActDialog> js_dialog,
                                 base::DictValue console_delta,
                                 base::DictValue network_delta,
                                 std::optional<base::DictValue> page_delta,
                                 bool allow_file_pages);

void StartActOp(content::WebContents* contents, ActArgs args, Reply out);

base::ScopedClosureRunner StartActOpCallback(content::WebContents* contents,
                                             ActArgs args,
                                             ActDone done);

}

#endif
