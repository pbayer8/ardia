#pragma once
#include <algorithm>
#include <functional>
#include <vector>
#include "base/functional/callback.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "net/cookies/cookie_options.h"
#include "url/gurl.h"
namespace network::mojom {
class CookieManager {
 public:
  void GetAllCookies(base::OnceCallback<void(const std::vector<net::CanonicalCookie>&)> callback) {
    if (before_answer) before_answer();
    std::move(callback).Run(cookies);
  }
  void SetCanonicalCookie(const net::CanonicalCookie& cookie,
                          const GURL&,
                          const net::CookieOptions&,
                          base::OnceCallback<void(net::CookieAccessResult)> callback) {
    ++sets;
    net::CookieAccessResult result;
    if (reject_all) {
      result.status.include = false;
    } else {
      std::erase_if(cookies, [&](const net::CanonicalCookie& other) { return other.IsEquivalent(cookie); });
      const base::Time created = cookie.CreationDate().is_null() ? base::Time::Now() : cookie.CreationDate();
      if (!cookie.IsExpired(created)) cookies.push_back(cookie);
    }
    std::move(callback).Run(result);
  }
  void FlushCookieStore(base::OnceCallback<void()> callback) { std::move(callback).Run(); }
  std::vector<net::CanonicalCookie> cookies;
  int sets = 0;
  bool reject_all = false;
  std::function<void()> before_answer;
};
}
