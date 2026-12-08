// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_screenshot_budget.h"

#include <algorithm>

#include "base/functional/bind.h"
#include "base/location.h"
#include "chrome/browser/ardia/ac_cli_screenshot.h"

namespace ardia {
namespace {

int64_t& Reserved() {
  static int64_t reserved = 0;
  return reserved;
}

void Release(int64_t bytes, ScreenshotBytes::Released released) {
  Reserved() = std::max<int64_t>(0, Reserved() - bytes);
  if (released) {
    released();
  }
}

}

bool ScreenshotBytes::Fit(int64_t bytes) {
  return Reserved() + bytes <= kScreenshotBytesInFlight;
}

std::unique_ptr<ScreenshotBytes> ScreenshotBytes::Reserve(int64_t bytes,
                                                          Released released) {
  return std::unique_ptr<ScreenshotBytes>(
      new ScreenshotBytes(bytes, released));
}

int64_t ScreenshotBytes::InFlight() {
  return Reserved();
}

ScreenshotBytes::ScreenshotBytes(int64_t bytes, Released released)
    : bytes_(bytes),
      released_(released),
      runner_(base::SequencedTaskRunner::GetCurrentDefault()) {
  Reserved() += bytes_;
}

ScreenshotBytes::~ScreenshotBytes() {
  if (runner_->RunsTasksInCurrentSequence()) {
    Release(bytes_, released_);
    return;
  }
  runner_->PostTask(FROM_HERE, base::BindOnce(&Release, bytes_, released_));
}

}
