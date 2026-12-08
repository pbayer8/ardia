#pragma once
class BrowserWindowInterface;

class BrowserCollectionObserver {
 public:
  virtual ~BrowserCollectionObserver() = default;
  virtual void OnBrowserCreated(BrowserWindowInterface*) {}
  virtual void OnBrowserClosed(BrowserWindowInterface*) {}
};
