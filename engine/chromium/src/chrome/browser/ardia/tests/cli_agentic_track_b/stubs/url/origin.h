#pragma once
#include <string>
#include "url/gurl.h"

namespace url {

struct SchemeHostPort {
  std::string serialized;
  std::string scheme_str;
  std::string Serialize() const { return serialized; }
  bool IsValid() const { return !serialized.empty() || !scheme_str.empty(); }
  const std::string& scheme() const { return scheme_str; }
  GURL GetURL() const {
    if (!serialized.empty()) return GURL(serialized + "/");
    if (!scheme_str.empty()) return GURL(scheme_str + ":///");
    return GURL();
  }
};

class Origin {
 public:
  Origin() = default;
  static Origin Create(const GURL& url) {
    if (url.SchemeIsBlob() && url.spec().size() > 5) {
      return Create(GURL(url.spec().substr(5)));
    }
    if (url.SchemeIsFileSystem() && url.spec().size() > 11) {
      return Create(GURL(url.spec().substr(11)));
    }
    Origin o;
    if (!url.is_valid()) {
      o.opaque_ = true;
      return o;
    }
    if (url.SchemeIsFile()) {
      o.opaque_ = true;
      o.scheme_ = "file";
      o.serialized_ = "file://";
      return o;
    }
    const bool standard = url.SchemeIsHTTPOrHTTPS() ||
                          url.SchemeIs("chrome") ||
                          url.SchemeIs("chrome-extension") ||
                          url.SchemeIs("chrome-untrusted") ||
                          url.SchemeIs("devtools") ||
                          url.SchemeIs("ardia");
    if (!standard) {
      o.opaque_ = true;
      return o;
    }
    const size_t auth = url.spec().find("://");
    if (auth == std::string::npos) {
      o.opaque_ = true;
      return o;
    }
    const size_t start = auth + 3;
    const size_t end = url.spec().find_first_of("/?#", start);
    std::string hostport =
        end == std::string::npos ? url.spec().substr(start) : url.spec().substr(start, end - start);
    const size_t at = hostport.find('@');
    if (at != std::string::npos) hostport = hostport.substr(at + 1);
    if (hostport.empty()) {
      o.opaque_ = true;
      return o;
    }
    o.opaque_ = false;
    o.scheme_ = url.scheme();
    o.serialized_ = url.scheme() + "://" + hostport;
    return o;
  }
  bool opaque() const { return opaque_; }
  const std::string& scheme() const { return scheme_; }
  std::string Serialize() const { return opaque_ ? "null" : serialized_; }
  GURL GetURL() const {
    if (opaque_) return GURL();
    return serialized_.empty() ? GURL() : GURL(serialized_ + "/");
  }
  SchemeHostPort GetTupleOrPrecursorTupleIfOpaque() const {
    return {serialized_, scheme_};
  }
  bool IsSameOriginWith(const Origin& other) const {
    return !opaque_ && !other.opaque_ && serialized_ == other.serialized_;
  }
  bool operator==(const Origin& other) const {
    return opaque_ == other.opaque_ && serialized_ == other.serialized_;
  }
 private:
  bool opaque_ = true;
  std::string scheme_;
  std::string serialized_;
};

}
