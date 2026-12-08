#pragma once
#include "content/public/browser/browser_context.h"

class Profile : public content::BrowserContext {
 public:
  static Profile* FromBrowserContext(content::BrowserContext* ctx) {
    return static_cast<Profile*>(ctx);
  }
};
