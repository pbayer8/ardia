#pragma once
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include "base/strings/string_util.h"
#include "base/time/time.h"
#include "net/cookies/cookie_constants.h"
#include "net/cookies/cookie_inclusion_status.h"
#include "net/cookies/cookie_partition_key.h"
#include "url/gurl.h"
namespace net {
class CanonicalCookie {
 public:
  struct Fields {
    std::string name;
    std::string value;
    std::string domain;
    std::string path = "/";
    base::Time creation;
    base::Time expiry;
    base::Time last_access;
    base::Time last_update;
    bool secure = false;
    bool http_only = false;
    CookieSameSite same_site = CookieSameSite::UNSPECIFIED;
    CookiePriority priority = COOKIE_PRIORITY_MEDIUM;
    std::optional<CookiePartitionKey> partition_key;
  };
  explicit CanonicalCookie(Fields fields) : fields_(std::move(fields)) {}
  static std::unique_ptr<CanonicalCookie> CreateSanitizedCookie(const GURL& url,
                                                                const std::string& name,
                                                                const std::string& value,
                                                                const std::string& domain,
                                                                const std::string& path,
                                                                base::Time creation_time,
                                                                base::Time expiration_time,
                                                                base::Time last_access_time,
                                                                bool secure,
                                                                bool http_only,
                                                                CookieSameSite same_site,
                                                                CookiePriority priority,
                                                                std::optional<CookiePartitionKey> partition_key,
                                                                CookieInclusionStatus* status) {
    std::optional<std::string> cookie_domain = CookieDomain(url.host(), domain);
    if (!url.is_valid() || name.empty() || !cookie_domain) {
      status->include = false;
      return nullptr;
    }
    return std::make_unique<CanonicalCookie>(Fields{name, value, *cookie_domain, path, creation_time,
                                                    ValidateAndAdjustExpiryDate(expiration_time, creation_time,
                                                                                secure || url.SchemeIsCryptographic()
                                                                                    ? CookieSourceScheme::kSecure
                                                                                    : CookieSourceScheme::kNonSecure),
                                                    last_access_time, base::Time::Now(), secure, http_only, same_site,
                                                    priority, std::move(partition_key)});
  }
  static inline bool time_limited_insecure_cookies = false;
  static base::Time ValidateAndAdjustExpiryDate(base::Time expiry_date,
                                                base::Time creation_date,
                                                CookieSourceScheme scheme) {
    if (expiry_date.is_null()) return expiry_date;
    const base::TimeDelta longest = time_limited_insecure_cookies && scheme != CookieSourceScheme::kSecure
                                        ? base::Hours(3)
                                        : base::Days(400);
    const base::Time latest = (creation_date.is_null() ? base::Time::Now() : creation_date) + longest;
    return expiry_date > latest ? latest : expiry_date;
  }
  static std::optional<std::string> CookieDomain(const std::string& host, const std::string& domain_attribute) {
    if (domain_attribute.empty()) return base::ToLowerASCII(host);
    std::string domain = base::ToLowerASCII(domain_attribute);
    if (domain.starts_with('.')) domain.erase(0, 1);
    const bool registrable = domain.find('.') != std::string::npos;
    if (!registrable) {
      return domain == host ? std::optional<std::string>(host) : std::nullopt;
    }
    if (host != domain && !host.ends_with("." + domain)) return std::nullopt;
    return "." + domain;
  }
  const std::string& Name() const { return fields_.name; }
  const std::string& Value() const { return fields_.value; }
  const std::string& Domain() const { return fields_.domain; }
  const std::string& Path() const { return fields_.path; }
  base::Time CreationDate() const { return fields_.creation; }
  base::Time ExpiryDate() const { return fields_.expiry; }
  base::Time LastAccessDate() const { return fields_.last_access; }
  base::Time LastUpdateDate() const { return fields_.last_update; }
  bool SecureAttribute() const { return fields_.secure; }
  bool IsHttpOnly() const { return fields_.http_only; }
  CookieSameSite SameSite() const { return fields_.same_site; }
  CookiePriority Priority() const { return fields_.priority; }
  const std::optional<CookiePartitionKey>& PartitionKey() const { return fields_.partition_key; }
  bool IsDomainCookie() const { return !fields_.domain.empty() && fields_.domain[0] == '.'; }
  bool IsHostCookie() const { return !IsDomainCookie(); }
  bool IsExpired(base::Time now) const { return !fields_.expiry.is_null() && fields_.expiry <= now; }
  bool IsEquivalent(const CanonicalCookie& other) const {
    return fields_.name == other.fields_.name && fields_.domain == other.fields_.domain &&
           fields_.path == other.fields_.path && fields_.partition_key == other.fields_.partition_key;
  }
  bool IncludedOn(const std::string& host) const {
    return IsDomainCookie() ? host == fields_.domain.substr(1) || host.ends_with(fields_.domain) : host == fields_.domain;
  }

 private:
  Fields fields_;
};
}
