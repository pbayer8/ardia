#pragma once
#include "chrome/browser/ui/tabs/tab_strip_model.h"

class BrowserWindowInterface {
 public:
  TabStripModel model;
  TabStripModel* GetTabStripModel() { return &model; }
};
