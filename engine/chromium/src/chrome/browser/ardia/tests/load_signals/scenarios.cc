#include <cstdio>
#include <limits>
#include <string>
#include <vector>

#include "chrome/browser/ardia/ac_load_signals.h"

namespace {

int failures = 0;

void Expect(bool ok, const char* what) {
  if (!ok) {
    std::printf("FAIL %s\n", what);
    ++failures;
  }
}

std::string Number(double value) {
  char text[32];
  std::snprintf(text, sizeof(text), "%g", value);
  return text;
}

struct Tab {
  ardia::LoadSignals signals;
  std::vector<std::string> sent;

  void Loading(bool shows_loading_ui) {
    if (signals.NoteLoadingUi(shows_loading_ui)) {
      sent.push_back(shows_loading_ui ? "loading" : "idle");
    }
  }

  void Progress(bool shows_loading_ui, double progress) {
    const ardia::LoadSignals::ProgressStep step = signals.NoteProgressTick(progress, shows_loading_ui);
    if (step.progress && step.progress_before_loading) {
      sent.push_back("progress " + Number(*step.progress));
    }
    if (step.loading_changed) {
      sent.push_back(shows_loading_ui ? "loading" : "idle");
    }
    if (step.progress && !step.progress_before_loading) {
      sent.push_back("progress " + Number(*step.progress));
    }
  }

  void Committed(bool main_frame, bool can_go_back, bool can_go_forward) {
    if (signals.NoteHistory(can_go_back, can_go_forward) || main_frame) {
      sent.push_back(std::string("history ") + (can_go_back ? "B" : "-") + (can_go_forward ? "F" : "-"));
    }
  }
};

void ExpectSent(const Tab& tab, const std::vector<std::string>& expected, const char* what) {
  if (tab.sent != expected) {
    std::printf("  got:");
    for (const std::string& entry : tab.sent) {
      std::printf(" [%s]", entry.c_str());
    }
    std::printf("\n");
  }
  Expect(tab.sent == expected, what);
}

void SubframeLoadsStayQuiet() {
  Tab tab;
  tab.Committed(true, false, false);
  tab.sent.clear();
  for (int run = 0; run < 240; ++run) {
    tab.Loading(false);
    tab.Progress(false, 0.1);
    tab.Progress(false, 0.6);
    tab.Committed(false, false, false);
    tab.Loading(false);
  }
  ExpectSent(tab, {}, "subframe loads never toggle loading, progress or history");
  Expect(!tab.signals.shows_loading_ui(), "the tab is idle after the subframe runs");
}

void TopFrameLoadsStillShow() {
  Tab tab;
  tab.Loading(true);
  tab.Progress(true, 0.1);
  tab.Progress(true, 0.1);
  tab.Progress(true, 0.5);
  tab.Committed(true, true, false);
  tab.Progress(true, 0.5);
  tab.Progress(false, 1.0);
  tab.Loading(false);
  tab.Progress(false, 0.0);
  ExpectSent(tab, {"loading", "progress 0.1", "progress 0.5", "history B-", "progress 1", "idle"},
             "a top-frame load shows once, coalesces repeats, and lands its final progress before going idle");
}

void TopFrameFinishesWhileAnIframeKeepsLoading() {
  Tab tab;
  tab.Loading(true);
  tab.Progress(true, 0.7);
  tab.Progress(false, 1.0);
  tab.Progress(false, 0.4);
  tab.Committed(false, false, false);
  tab.Loading(false);
  ExpectSent(tab, {"loading", "progress 0.7", "progress 1", "idle", "history --"},
             "the top frame finishing hides the loading UI while the iframe keeps loading quietly");
}

void ProgressRestartsWithEachLoad() {
  Tab tab;
  tab.Loading(true);
  tab.Progress(true, 1.0);
  tab.Loading(false);
  tab.Loading(true);
  tab.Progress(true, 1.0);
  ExpectSent(tab, {"loading", "progress 1", "idle", "loading", "progress 1"},
             "a new load reports its progress even when it matches the last load's");
}

void SubframeLoadPromotedByTopFrameNavigation() {
  Tab tab;
  tab.Loading(false);
  tab.Progress(false, 0.3);
  tab.Progress(true, 0.3);
  tab.Progress(true, 0.8);
  ExpectSent(tab, {"loading", "progress 0.3", "progress 0.8"},
             "a top-frame navigation during a subframe load shows the loading UI before its progress");
}

void InvalidProgressIsRejected() {
  Tab tab;
  tab.Loading(true);
  tab.Progress(true, std::numeric_limits<double>::quiet_NaN());
  tab.Progress(true, std::numeric_limits<double>::quiet_NaN());
  tab.Progress(true, std::numeric_limits<double>::infinity());
  tab.Progress(true, -std::numeric_limits<double>::infinity());
  tab.Progress(true, 1.5);
  tab.Progress(true, 9.0);
  tab.Progress(true, -0.5);
  ExpectSent(tab, {"loading", "progress 1", "progress 0"}, "NaN and infinities are dropped, out-of-range values clamp");
  Expect(!ardia::LoadSignals::Sanitized(std::numeric_limits<double>::quiet_NaN()), "NaN never sanitizes");
  Expect(ardia::LoadSignals::Sanitized(2.0) == 1.0, "progress above one clamps to one");
  Expect(ardia::LoadSignals::Sanitized(-1.0) == 0.0, "progress below zero clamps to zero");
}

void HistoryFollowsRealChanges() {
  Tab tab;
  tab.Committed(true, false, false);
  tab.Committed(false, false, false);
  tab.Committed(false, true, false);
  tab.Committed(false, true, false);
  tab.Committed(true, true, false);
  tab.Committed(false, false, true);
  ExpectSent(tab, {"history --", "history B-", "history B-", "history -F"},
             "history reports every top-frame commit and every subframe change, never a repeat");
}

}

int main() {
  SubframeLoadsStayQuiet();
  TopFrameLoadsStillShow();
  TopFrameFinishesWhileAnIframeKeepsLoading();
  ProgressRestartsWithEachLoad();
  SubframeLoadPromotedByTopFrameNavigation();
  InvalidProgressIsRejected();
  HistoryFollowsRealChanges();
  if (failures) {
    return 1;
  }
  std::printf("load signals scenarios passed\n");
  return 0;
}
