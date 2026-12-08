#pragma once
#include "url/origin.h"

namespace network {
inline bool IsOriginPotentiallyTrustworthy(const url::Origin& origin) {
  return !origin.opaque() && origin.Serialize().starts_with("https://");
}
}
