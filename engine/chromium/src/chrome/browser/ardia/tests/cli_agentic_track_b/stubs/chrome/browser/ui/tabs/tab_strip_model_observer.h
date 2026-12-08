#pragma once
#include <vector>

namespace content {
class WebContents;
}

class TabStripModel;

struct TabStripModelChange {
  enum Type { kInserted, kRemoved, kReplaced };
  struct Insert {
    struct Entry {
      content::WebContents* contents = nullptr;
    };
    std::vector<Entry> contents;
  };
  struct Replace {
    content::WebContents* new_contents = nullptr;
  };
  Type type() const { return type_; }
  const Insert* GetInsert() const { return &insert_; }
  const Replace* GetReplace() const { return &replace_; }
  Type type_ = kInserted;
  Insert insert_;
  Replace replace_;
};

struct TabStripSelectionChange {};

class TabStripModelObserver {
 public:
  virtual ~TabStripModelObserver() = default;
  virtual void OnTabStripModelChanged(TabStripModel*,
                                      const TabStripModelChange&,
                                      const TabStripSelectionChange&) {}
};
