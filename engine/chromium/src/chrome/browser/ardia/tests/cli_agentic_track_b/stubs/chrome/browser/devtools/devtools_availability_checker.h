#pragma once
#include <functional>
#include "url/gurl.h"

class Profile;
namespace content {
class RenderFrameHost;
class WebContents;
}

inline bool& StubInspectionAllowed() {
  static bool allowed = true;
  return allowed;
}

inline std::function<bool(const GURL&)>& StubUrlInspectionFilter() {
  static std::function<bool(const GURL&)> filter;
  return filter;
}

inline bool IsInspectionAllowed(Profile*, content::WebContents*) {
  return StubInspectionAllowed();
}

inline bool IsInspectionAllowed(Profile*, content::RenderFrameHost*) {
  return StubInspectionAllowed();
}

inline bool IsInspectionAllowed(Profile*, const GURL& url) {
  if (!StubInspectionAllowed()) return false;
  if (StubUrlInspectionFilter()) return StubUrlInspectionFilter()(url);
  return true;
}
