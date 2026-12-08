// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_engine.h"

#include <algorithm>
#include <cmath>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/barrier_callback.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/time/time.h"
#include "base/types/expected.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_sensitive_args.h"
#include "chrome/browser/ardia/ac_storage_clears.h"
#include "content/public/browser/storage_partition.h"
#include "net/base/schemeful_site.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "net/cookies/cookie_constants.h"
#include "net/cookies/cookie_inclusion_status.h"
#include "net/cookies/cookie_options.h"
#include "net/cookies/cookie_partition_key.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "url/gurl.h"
#include "url/third_party/mozilla/url_parse.h"

namespace ardia {
namespace {

constexpr size_t kMaxCookies = 1000;
constexpr size_t kMaxArgsBytes = 4 * 1024 * 1024;

std::optional<base::Time> TimeArg(const base::DictValue& dict,
                                  std::string_view key) {
  std::optional<double> ms = dict.FindDouble(key);
  if (!ms || !std::isfinite(*ms) || *ms <= 0) {
    return std::nullopt;
  }
  return base::Time::FromMillisecondsSinceUnixEpoch(*ms);
}

std::string_view StringArg(const base::DictValue& dict, std::string_view key) {
  const std::string* value = dict.FindString(key);
  return value ? std::string_view(*value) : std::string_view();
}

net::CookieSameSite SameSiteArg(std::string_view value) {
  if (value == "none") {
    return net::CookieSameSite::NO_RESTRICTION;
  }
  if (value == "lax") {
    return net::CookieSameSite::LAX_MODE;
  }
  if (value == "strict") {
    return net::CookieSameSite::STRICT_MODE;
  }
  return net::CookieSameSite::UNSPECIFIED;
}

net::CookiePriority PriorityArg(std::string_view value) {
  if (value == "low") {
    return net::COOKIE_PRIORITY_LOW;
  }
  if (value == "high") {
    return net::COOKIE_PRIORITY_HIGH;
  }
  return net::COOKIE_PRIORITY_MEDIUM;
}

int PortArg(const base::DictValue& dict) {
  if (std::optional<int> port = dict.FindInt("sourcePort")) {
    return *port;
  }
  std::optional<double> port = dict.FindDouble("sourcePort");
  if (port && std::isfinite(*port) && *port >= 0 && *port <= 65535) {
    return static_cast<int>(*port);
  }
  return url::PORT_UNSPECIFIED;
}

base::Time CreationKeepingExpiry(base::Time creation,
                                 std::optional<base::Time> expires,
                                 net::CookieSourceScheme scheme,
                                 net::CookieSameSite same_site,
                                 base::Time now) {
  if (!expires) {
    return creation;
  }
  const base::TimeDelta longest_lifetime =
      net::CanonicalCookie::ValidateAndAdjustExpiryDate(base::Time::Max(), now,
                                                        scheme) -
      now;
  if (*expires - longest_lifetime <= creation) {
    return creation;
  }
  const base::Time latest =
      same_site == net::CookieSameSite::UNSPECIFIED
          ? std::max(creation,
                     now - net::kLaxAllowUnsafeMaxAge - base::Seconds(1))
          : now;
  return std::min(*expires - longest_lifetime, latest);
}

struct Imported {
  std::unique_ptr<net::CanonicalCookie> cookie;
  GURL source_url;
  base::Time created;
  bool dated = false;
  std::string site;
  StorageClears::Mark mark;
  std::string partition_site;
  StorageClears::Mark partition_mark;
};

std::optional<Imported> ToCookie(const base::Value& entry, base::Time now) {
  const base::DictValue* dict = entry.GetIfDict();
  if (!dict) {
    return std::nullopt;
  }
  const std::string* name = dict->FindString("name");
  const std::string* value = dict->FindString("value");
  const std::string* domain = dict->FindString("domain");
  const std::string* path = dict->FindString("path");
  if (!name || !value || !domain || !path || domain->empty()) {
    return std::nullopt;
  }
  const bool secure = dict->FindBool("secure").value_or(false);
  const bool source_secure = StringArg(*dict, "sourceScheme") == "secure";
  const int source_port = PortArg(*dict);

  const bool domain_cookie = domain->starts_with('.');
  std::string_view host = *domain;
  if (domain_cookie) {
    host.remove_prefix(1);
  }
  std::string spec = secure || source_secure ? "https://" : "http://";
  spec.append(host);
  if (source_port > 0 && source_port <= 65535) {
    spec.append(":").append(base::NumberToString(source_port));
  }
  spec.append(*path);
  GURL source_url(spec);
  if (!source_url.is_valid()) {
    return std::nullopt;
  }

  const std::optional<base::Time> created = TimeArg(*dict, "created");
  base::Time creation = created.value_or(now);
  if (creation > now) {
    creation = now;
  }
  const std::optional<base::Time> expires = TimeArg(*dict, "expires");
  const net::CookieSameSite same_site =
      SameSiteArg(StringArg(*dict, "sameSite"));
  const base::Time stored_creation = CreationKeepingExpiry(
      creation, expires,
      secure || source_url.SchemeIsCryptographic()
          ? net::CookieSourceScheme::kSecure
          : net::CookieSourceScheme::kNonSecure,
      same_site, now);
  base::Time last_access = TimeArg(*dict, "lastAccess").value_or(creation);
  if (last_access < stored_creation) {
    last_access = stored_creation;
  }
  if (last_access > now) {
    last_access = now;
  }

  std::optional<net::CookiePartitionKey> partition_key;
  if (const base::DictValue* key = dict->FindDict("partitionKey")) {
    const std::string* site = key->FindString("topLevelSite");
    base::expected<std::optional<net::CookiePartitionKey>, std::string> parsed =
        net::CookiePartitionKey::FromStorage(
            site ? *site : std::string(),
            key->FindBool("crossSite").value_or(false));
    if (!parsed.has_value()) {
      return std::nullopt;
    }
    partition_key = std::move(parsed).value();
  }

  net::CookieInclusionStatus status;
  std::unique_ptr<net::CanonicalCookie> cookie =
      net::CanonicalCookie::CreateSanitizedCookie(
          source_url, *name, *value, domain_cookie ? *domain : std::string(),
          *path, stored_creation, expires.value_or(base::Time()), last_access,
          secure, dict->FindBool("httpOnly").value_or(false), same_site,
          PriorityArg(StringArg(*dict, "priority")), std::move(partition_key),
          &status);
  if (!cookie || cookie->IsExpired(now)) {
    return std::nullopt;
  }
  if (cookie->Domain() != base::ToLowerASCII(*domain) ||
      cookie->Path() != *path) {
    return std::nullopt;
  }
  return Imported{std::move(cookie),
                  std::move(source_url),
                  creation,
                  created.has_value(),
                  std::string(),
                  StorageClears::Mark(),
                  std::string(),
                  StorageClears::Mark()};
}

struct Counts {
  int imported = 0;
  int rejected = 0;
  int existing = 0;
  int replaced = 0;
  int same_site_kept = 0;
  int stopped_by_clear = 0;
};

enum class Existing { kKeep, kReplaceOlder };

std::optional<net::CookieSameSite> ChromiumSameSiteWebKitCannotTell(
    const net::CanonicalCookie& carried,
    const net::CanonicalCookie& present) {
  const bool webkit_has_no_none =
      present.SameSite() == net::CookieSameSite::NO_RESTRICTION &&
      carried.SameSite() == net::CookieSameSite::UNSPECIFIED &&
      carried.SecureAttribute();
  if (webkit_has_no_none) {
    return present.SameSite();
  }
  return std::nullopt;
}

bool Changed(const net::CanonicalCookie& from,
             const net::CanonicalCookie& to,
             net::CookieSameSite to_same_site) {
  return from.Value() != to.Value() || from.ExpiryDate() != to.ExpiryDate() ||
         from.SecureAttribute() != to.SecureAttribute() ||
         from.IsHttpOnly() != to.IsHttpOnly() ||
         from.SameSite() != to_same_site;
}

bool Supersedes(const Imported& imported,
                const net::CanonicalCookie& present,
                net::CookieSameSite same_site) {
  return imported.dated && Changed(present, *imported.cookie, same_site) &&
         imported.created >
             std::max(present.CreationDate(), present.LastUpdateDate());
}

bool TakeSameSite(Imported& imported, net::CookieSameSite same_site) {
  const net::CanonicalCookie& carried = *imported.cookie;
  net::CookieInclusionStatus status;
  std::unique_ptr<net::CanonicalCookie> kept =
      net::CanonicalCookie::CreateSanitizedCookie(
          imported.source_url, carried.Name(), carried.Value(),
          carried.IsDomainCookie() ? carried.Domain() : std::string(),
          carried.Path(), carried.CreationDate(), carried.ExpiryDate(),
          carried.LastAccessDate(), carried.SecureAttribute(),
          carried.IsHttpOnly(), same_site, carried.Priority(),
          carried.PartitionKey(), &status);
  if (!kept || !kept->IsEquivalent(carried) || kept->SameSite() != same_site) {
    return false;
  }
  imported.cookie = std::move(kept);
  return true;
}

network::mojom::CookieManager* CookieManagerOf(Profile* profile) {
  return profile->GetDefaultStoragePartition()
      ->GetCookieManagerForBrowserProcess();
}

struct Write {
  const Imported* imported;
  bool replaces;
  bool same_site_kept;
};

enum class Outcome { kRejected, kImported, kReplaced, kReplacedSameSiteKept };

void Written(base::WeakPtr<Profile> profile,
             Counts counts,
             Reply reply,
             const std::vector<Outcome>& results) {
  for (Outcome outcome : results) {
    switch (outcome) {
      case Outcome::kRejected:
        ++counts.rejected;
        break;
      case Outcome::kImported:
        ++counts.imported;
        break;
      case Outcome::kReplaced:
        ++counts.replaced;
        break;
      case Outcome::kReplacedSameSiteKept:
        ++counts.replaced;
        ++counts.same_site_kept;
        break;
    }
  }
  if (!profile) {
    return reply.Error("profile closed");
  }
  CookieManagerOf(profile.get())
      ->FlushCookieStore(base::BindOnce(
          [](Reply reply, Counts counts) {
            reply.Send(base::DictValue()
                           .Set("imported", counts.imported)
                           .Set("rejected", counts.rejected)
                           .Set("existing", counts.existing)
                           .Set("replaced", counts.replaced)
                           .Set("sameSiteKept", counts.same_site_kept)
                           .Set("stoppedByClear", counts.stopped_by_clear));
          },
          std::move(reply), counts));
}

bool NewerInBatch(const Imported& candidate, const Imported& held) {
  if (candidate.dated != held.dated) {
    return candidate.dated;
  }
  return candidate.created > held.created;
}

std::vector<Imported*> NewestOfEachCookie(std::vector<Imported>& cookies,
                                          Counts& counts) {
  std::map<std::string_view, std::vector<size_t>> by_domain;
  std::vector<Imported*> newest;
  for (Imported& imported : cookies) {
    std::vector<size_t>& same_domain = by_domain[imported.cookie->Domain()];
    auto held = std::ranges::find_if(same_domain, [&](size_t index) {
      return imported.cookie->IsEquivalent(*newest[index]->cookie);
    });
    if (held == same_domain.end()) {
      same_domain.push_back(newest.size());
      newest.push_back(&imported);
      continue;
    }
    ++counts.existing;
    if (NewerInBatch(imported, *newest[*held])) {
      newest[*held] = &imported;
    }
  }
  return newest;
}

void WriteNew(base::WeakPtr<Profile> profile,
              std::vector<Imported> cookies,
              Existing existing,
              Counts counts,
              Reply reply,
              const std::vector<net::CanonicalCookie>& present) {
  if (!profile) {
    return reply.Error("profile closed");
  }
  std::map<std::string_view, std::vector<const net::CanonicalCookie*>>
      by_domain;
  for (const net::CanonicalCookie& cookie : present) {
    by_domain[cookie.Domain()].push_back(&cookie);
  }
  const base::Time now = base::Time::Now();
  counts.rejected += static_cast<int>(
      std::erase_if(cookies, [now](const Imported& imported) {
        return imported.cookie->IsExpired(now);
      }));
  std::vector<Write> writes;
  const StorageClears& clears = StateFor<StorageClears>(profile.get());
  for (Imported* newest : NewestOfEachCookie(cookies, counts)) {
    Imported& imported = *newest;
    if (!clears.StillAsMarked(imported.site, imported.mark) ||
        (!imported.partition_site.empty() &&
         !clears.StillAsMarked(imported.partition_site,
                               imported.partition_mark))) {
      ++counts.stopped_by_clear;
      continue;
    }
    const std::vector<const net::CanonicalCookie*>& same_domain =
        by_domain[imported.cookie->Domain()];
    auto equivalent = std::ranges::find_if(
        same_domain, [&](const net::CanonicalCookie* other) {
          return imported.cookie->IsEquivalent(*other);
        });
    if (equivalent == same_domain.end()) {
      writes.push_back({&imported, false, false});
      continue;
    }
    if (existing != Existing::kReplaceOlder) {
      ++counts.existing;
      continue;
    }
    const std::optional<net::CookieSameSite> chromium_same_site =
        ChromiumSameSiteWebKitCannotTell(*imported.cookie, **equivalent);
    if (!Supersedes(imported, **equivalent,
                    chromium_same_site.value_or(imported.cookie->SameSite()))) {
      ++counts.existing;
      continue;
    }
    const bool same_site_kept =
        chromium_same_site && TakeSameSite(imported, *chromium_same_site);
    writes.push_back({&imported, true, same_site_kept});
  }

  base::RepeatingCallback<void(Outcome)> barrier =
      base::BarrierCallback<Outcome>(
          writes.size(),
          base::BindOnce(&Written, profile, counts, std::move(reply)));
  network::mojom::CookieManager* manager = CookieManagerOf(profile.get());
  for (const Write& write : writes) {
    const Outcome landed = !write.replaces ? Outcome::kImported
                           : write.same_site_kept
                               ? Outcome::kReplacedSameSiteKept
                               : Outcome::kReplaced;
    manager->SetCanonicalCookie(
        *write.imported->cookie, write.imported->source_url,
        net::CookieOptions::MakeAllInclusive(),
        base::BindOnce(
            [](base::RepeatingCallback<void(Outcome)> done, Outcome landed,
               net::CookieAccessResult result) {
              done.Run(result.status.IsInclude() ? landed : Outcome::kRejected);
            },
            barrier, landed));
  }
}

}
}

AC_PROFILE_CALL(ac_cookies_import, ardia::Sensitive{ardia::kMaxArgsBytes}) {
  std::vector<ardia::Imported> cookies;
  ardia::Counts counts;
  const base::ListValue* list = call.args().FindList("cookies");
  if (!list) {
    return call.TakeReply().Error("cookies must be a list");
  }
  if (list->size() > ardia::kMaxCookies) {
    return call.TakeReply().Error("too many cookies in one call");
  }
  const base::Time now = base::Time::Now();
  const ardia::StorageClears& clears =
      ardia::StateFor<ardia::StorageClears>(call.profile());
  cookies.reserve(list->size());
  for (const base::Value& entry : *list) {
    std::optional<ardia::Imported> cookie =
        ardia::ToCookie(entry, now);
    if (cookie) {
      cookie->site = ardia::RegistrableDomainOf(cookie->source_url);
      cookie->mark = clears.MarkFor(cookie->site);
      if (const std::optional<net::CookiePartitionKey>& key =
              cookie->cookie->PartitionKey();
          key.has_value() && key->IsSerializeable()) {
        std::string partition_site =
            ardia::RegistrableDomainOf(key->site().GetURL());
        if (!partition_site.empty() && partition_site != cookie->site) {
          cookie->partition_mark = clears.MarkFor(partition_site);
          cookie->partition_site = std::move(partition_site);
        }
      }
      cookies.push_back(std::move(*cookie));
    } else {
      ++counts.rejected;
    }
  }

  if (cookies.empty()) {
    return call.TakeReply().Send(base::DictValue()
                                     .Set("imported", 0)
                                     .Set("rejected", counts.rejected)
                                     .Set("existing", 0)
                                     .Set("replaced", 0)
                                     .Set("sameSiteKept", 0)
                                     .Set("stoppedByClear", 0));
  }
  const ardia::Existing existing = call.Bool("replaceOlder")
                                       ? ardia::Existing::kReplaceOlder
                                       : ardia::Existing::kKeep;
  ardia::CookieManagerOf(call.profile())
      ->GetAllCookies(base::BindOnce(&ardia::WriteNew,
                                     call.profile()->GetWeakPtr(),
                                     std::move(cookies), existing, counts,
                                     call.TakeReply()));
}
