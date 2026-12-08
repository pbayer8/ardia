#pragma once
#include <cstdint>
#include <string>
#include "base/time/time.h"
#include "services/network/public/cpp/request_destination.h"
#include "url/gurl.h"

namespace network::mojom {
struct LoadTimingInfo {
  base::TimeTicks request_start;
};
}

namespace blink::mojom {
struct ResourceLoadInfo {
  GURL final_url;
  GURL original_url;
  std::string method = "GET";
  int http_status_code = 200;
  int net_error = 0;
  network::mojom::RequestDestination request_destination =
      network::mojom::RequestDestination::kEmpty;
  network::mojom::LoadTimingInfo load_timing_info;
};
}
