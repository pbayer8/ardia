// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_LOAD_SIGNALS_H_
#define CHROME_BROWSER_ARDIA_AC_LOAD_SIGNALS_H_

#include <algorithm>
#include <cmath>
#include <optional>
#include <utility>

namespace ardia {

class LoadSignals {
 public:
  struct ProgressStep {
    std::optional<double> progress;
    bool loading_changed = false;
    bool progress_before_loading = false;
  };

  static std::optional<double> Sanitized(double progress) {
    if (!std::isfinite(progress)) {
      return std::nullopt;
    }
    return std::clamp(progress, 0.0, 1.0);
  }

  bool NoteLoadingUi(bool shows_loading_ui) {
    if (shows_loading_ui == shows_loading_ui_) {
      return false;
    }
    shows_loading_ui_ = shows_loading_ui;
    progress_.reset();
    return true;
  }

  std::optional<double> NoteProgress(double progress) {
    const std::optional<double> sanitized = Sanitized(progress);
    if (!sanitized || !shows_loading_ui_ || progress_ == sanitized) {
      return std::nullopt;
    }
    progress_ = sanitized;
    return sanitized;
  }

  ProgressStep NoteProgressTick(double progress, bool shows_loading_ui) {
    ProgressStep step;
    step.progress_before_loading = shows_loading_ui_ && !shows_loading_ui;
    if (step.progress_before_loading) {
      step.progress = NoteProgress(progress);
      step.loading_changed = NoteLoadingUi(shows_loading_ui);
    } else {
      step.loading_changed = NoteLoadingUi(shows_loading_ui);
      step.progress = NoteProgress(progress);
    }
    return step;
  }

  bool NoteHistory(bool can_go_back, bool can_go_forward) {
    const std::pair<bool, bool> history{can_go_back, can_go_forward};
    if (history_ == history) {
      return false;
    }
    history_ = history;
    return true;
  }

  bool shows_loading_ui() const { return shows_loading_ui_; }

 private:
  bool shows_loading_ui_ = false;
  std::optional<double> progress_;
  std::optional<std::pair<bool, bool>> history_;
};

}

#endif
