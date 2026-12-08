#pragma once
#include <string>
#include <string_view>

class GURL {
 public:
  class Replacements {
   public:
    void ClearUsername() { clear_user_ = true; }
    void ClearPassword() { clear_pass_ = true; }
    void ClearQuery() { clear_query_ = true; }
    void ClearRef() { clear_ref_ = true; }
    bool clear_user_ = false;
    bool clear_pass_ = false;
    bool clear_query_ = false;
    bool clear_ref_ = false;
  };

  GURL() = default;
  explicit GURL(std::string_view spec) : spec_(spec) {
    const size_t colon = spec_.find(':');
    valid_ = colon != std::string::npos && colon > 0 &&
             spec_.find('\n') == std::string::npos &&
             spec_.find('\r') == std::string::npos &&
             spec_.find('\0') == std::string::npos;
    if (valid_) {
      scheme_ = spec_.substr(0, colon);
      for (char& c : scheme_) {
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
      }
      if ((scheme_ == "http" || scheme_ == "https") &&
          !spec_.substr(colon).starts_with("://")) {
        valid_ = false;
      }
    }
  }

  bool is_valid() const { return valid_; }
  bool is_empty() const { return spec_.empty(); }
  const std::string& spec() const { return spec_; }
  std::string scheme() const { return scheme_; }
  bool SchemeIs(std::string_view s) const { return valid_ && scheme_ == s; }
  bool SchemeIsFile() const { return SchemeIs("file"); }
  bool SchemeIsHTTPOrHTTPS() const {
    return SchemeIs("http") || SchemeIs("https");
  }
  bool SchemeIsWSOrWSS() const { return SchemeIs("ws") || SchemeIs("wss"); }
  bool SchemeIsBlob() const { return SchemeIs("blob"); }
  bool SchemeIsFileSystem() const { return SchemeIs("filesystem"); }
  bool IsAboutBlank() const { return spec_ == "about:blank"; }
  std::string host() const {
    if (!valid_) return {};
    const size_t auth = spec_.find("://");
    if (auth == std::string::npos) return {};
    size_t start = auth + 3;
    const size_t slash = spec_.find_first_of("/?#", start);
    const size_t at = spec_.find('@', start);
    if (at != std::string::npos && (slash == std::string::npos || at < slash)) {
      start = at + 1;
    }
    const size_t end = slash == std::string::npos ? spec_.size() : slash;
    std::string hp = spec_.substr(start, end - start);
    const size_t colon = hp.rfind(':');
    if (colon != std::string::npos) hp.erase(colon);
    return hp;
  }
  bool has_username() const {
    if (!valid_) return false;
    const size_t auth = spec_.find("://");
    if (auth == std::string::npos) return false;
    const size_t start = auth + 3;
    const size_t slash = spec_.find_first_of("/?#", start);
    const size_t at = spec_.find('@', start);
    return at != std::string::npos && (slash == std::string::npos || at < slash);
  }
  bool has_password() const {
    if (!has_username()) return false;
    const size_t start = spec_.find("://") + 3;
    const size_t at = spec_.find('@', start);
    const size_t colon = spec_.find(':', start);
    return colon != std::string::npos && colon < at;
  }
  bool has_query() const { return valid_ && spec_.find('?') != std::string::npos; }
  bool has_ref() const { return valid_ && spec_.find('#') != std::string::npos; }

  GURL ReplaceComponents(const Replacements& r) const {
    if (!valid_) return *this;
    std::string out = spec_;
    if (r.clear_ref_) {
      const size_t hash = out.find('#');
      if (hash != std::string::npos) out.erase(hash);
    }
    if (r.clear_query_) {
      const size_t q = out.find('?');
      if (q != std::string::npos) {
        const size_t hash = out.find('#', q);
        if (hash == std::string::npos) {
          out.erase(q);
        } else {
          out.erase(q, hash - q);
        }
      }
    }
    if (r.clear_user_ || r.clear_pass_) {
      const size_t auth = out.find("://");
      if (auth != std::string::npos) {
        const size_t start = auth + 3;
        const size_t slash = out.find_first_of("/?#", start);
        const size_t at = out.find('@', start);
        if (at != std::string::npos && (slash == std::string::npos || at < slash)) {
          if (r.clear_user_ && r.clear_pass_) {
            out.erase(start, at - start + 1);
          } else if (r.clear_pass_) {
            const size_t colon = out.find(':', start);
            if (colon != std::string::npos && colon < at) {
              out.erase(colon, at - colon);
            }
          }
        }
      }
    }
    return GURL(out);
  }

 private:
  std::string spec_;
  std::string scheme_;
  bool valid_ = false;
};
