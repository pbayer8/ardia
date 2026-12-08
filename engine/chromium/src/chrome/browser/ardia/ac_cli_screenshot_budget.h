// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_BUDGET_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_SCREENSHOT_BUDGET_H_

#include <cstdint>
#include <memory>

#include "base/memory/scoped_refptr.h"
#include "base/task/sequenced_task_runner.h"

namespace ardia {

class ScreenshotBytes {
 public:
  using Released = void (*)();

  static bool Fit(int64_t bytes);
  static std::unique_ptr<ScreenshotBytes> Reserve(int64_t bytes,
                                                  Released released);
  static int64_t InFlight();

  ScreenshotBytes(const ScreenshotBytes&) = delete;
  ScreenshotBytes& operator=(const ScreenshotBytes&) = delete;
  ~ScreenshotBytes();

  int64_t bytes() const { return bytes_; }

 private:
  ScreenshotBytes(int64_t bytes, Released released);

  const int64_t bytes_;
  const Released released_;
  scoped_refptr<base::SequencedTaskRunner> runner_;
};

using ScreenshotReservation = std::unique_ptr<ScreenshotBytes>;

}

#endif
