#pragma once
#include <string_view>

namespace network::mojom {
enum class RequestDestination {
  kEmpty,
  kDocument,
  kScript,
  kStyle,
  kImage,
  kFont,
  kFetch,
  kXhr,
};
}

namespace network {
inline const char* RequestDestinationToString(mojom::RequestDestination d) {
  switch (d) {
    case mojom::RequestDestination::kDocument: return "document";
    case mojom::RequestDestination::kScript: return "script";
    case mojom::RequestDestination::kStyle: return "style";
    case mojom::RequestDestination::kImage: return "image";
    case mojom::RequestDestination::kFont: return "font";
    case mojom::RequestDestination::kFetch: return "fetch";
    case mojom::RequestDestination::kXhr: return "xhr";
    case mojom::RequestDestination::kEmpty: return "";
  }
  return "";
}
}
