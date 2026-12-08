#pragma once
#include <functional>
#include <vector>
#include "chrome/browser/ui/browser_window/public/browser_collection_observer.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"

class BrowserCollection {
 public:
  std::vector<BrowserWindowInterface*> browsers;
  void AddObserver(BrowserCollectionObserver*) {}
  void RemoveObserver(BrowserCollectionObserver*) {}
  void ForEach(std::function<bool(BrowserWindowInterface*)> fn) {
    for (auto* b : browsers) {
      if (!fn(b)) break;
    }
  }
};

class GlobalBrowserCollection : public BrowserCollection {
 public:
  static GlobalBrowserCollection* GetInstance() {
    static GlobalBrowserCollection inst;
    return &inst;
  }
};
