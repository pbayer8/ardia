#pragma once
#include <string>
#include <string_view>
#include <utility>
#include "base/values.h"

class GURL {
 public:
  class Replacements {
   public:
    void ClearUsername() {}
    void ClearPassword() {}
    void ClearQuery() {}
    void ClearRef() {}
  };
  GURL() = default;
  explicit GURL(std::string spec) : spec_(std::move(spec)) {}
  bool is_valid() const { return !spec_.empty() && spec_.find(':') != std::string::npos; }
  const std::string& spec() const { return spec_; }
  std::string scheme() const {
    const size_t colon = spec_.find(':');
    return colon == std::string::npos ? std::string() : spec_.substr(0, colon);
  }
  bool SchemeIs(std::string_view scheme) const {
    return spec_.size() > scheme.size() && spec_[scheme.size()] == ':' &&
           spec_.compare(0, scheme.size(), scheme) == 0;
  }
  bool SchemeIsFile() const { return spec_.starts_with("file:"); }
  bool SchemeIsHTTPOrHTTPS() const { return SchemeIs("http") || SchemeIs("https"); }
  bool IsAboutBlank() const { return spec_ == "about:blank"; }
  GURL ReplaceComponents(const Replacements&) const { return *this; }
 private:
  std::string spec_;
};

namespace content {
class RenderFrameHost;
class WebContents;
}

namespace blink {
inline double ZoomLevelToZoomFactor(double) { return 1.0; }
}

class PrefChangeRegistrar {};

namespace ardia {

class Reply {
 public:
  std::function<void(base::DictValue)> on_ok;
  std::function<void(std::string)> on_err;
  void Send(base::DictValue v) { if (on_ok) on_ok(std::move(v)); }
  void Error(std::string e) { if (on_err) on_err(std::move(e)); }
};

class ArgsCall {
 public:
  base::DictValue args_;
  Reply reply_;
  const base::DictValue& args() const { return args_; }
  Reply TakeReply() { return std::move(reply_); }
  std::string String(std::string_view k) const {
    const std::string* s = args_.FindString(k);
    return s ? *s : std::string();
  }
  bool Bool(std::string_view k, bool fallback = false) const {
    return args_.FindBool(k).value_or(fallback);
  }
};

inline content::WebContents*& StubTab() {
  static content::WebContents* tab = nullptr;
  return tab;
}
inline content::WebContents* TabWithId(int) { return StubTab(); }

inline void Emit(const char*, content::WebContents*, base::DictValue) {}

}

#define AC_ARGS_CALL(name) void name(ardia::ArgsCall& call)
