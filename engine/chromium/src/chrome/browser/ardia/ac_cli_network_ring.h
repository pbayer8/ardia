// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_NETWORK_RING_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_NETWORK_RING_H_

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>

#include "base/types/expected.h"
#include "base/values.h"

class GURL;

namespace content {
class WebContents;
}

namespace ardia {

inline constexpr size_t kNetworkRingSize = 200;
inline constexpr size_t kNetworkDeltaMax = 200;
inline constexpr int64_t kSlowNetworkRequestMs = 2000;

struct NetworkRingCursor {
  uint64_t seq = 0;
  double generation = 0;
};

std::string SanitizeNetworkUrl(const GURL& url);

bool ShouldRecordNetworkLoad(int net_error,
                             int http_status_code,
                             int64_t duration_ms);

void InstallCliNetworkRing();

void WatchNetworkOf(content::WebContents* contents);

NetworkRingCursor CurrentNetworkCursor(content::WebContents* contents);

base::expected<base::DictValue, std::string> NetworkDelta(
    content::WebContents* contents,
    uint64_t after,
    std::optional<double> generation,
    size_t limit,
    bool allow_file_pages = true);

base::DictValue NetworkRingTotals();

}

#endif
