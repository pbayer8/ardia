#pragma once
#include <vector>
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"

class TabStripModel {
 public:
  std::vector<content::WebContents*> tabs;
  int count() const { return static_cast<int>(tabs.size()); }
  content::WebContents* GetWebContentsAt(int i) const { return tabs[static_cast<size_t>(i)]; }
  void AddObserver(TabStripModelObserver*) {}
  void RemoveObserver(TabStripModelObserver*) {}
};
