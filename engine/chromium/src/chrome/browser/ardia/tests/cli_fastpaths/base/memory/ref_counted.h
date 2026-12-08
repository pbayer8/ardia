#pragma once
#include <utility>
#include "base/memory/scoped_refptr.h"

namespace base {

template <typename T>
class RefCounted {
 public:
  void AddRef() const { ++refs_; }
  void Release() const {
    if (--refs_ == 0) {
      delete static_cast<const T*>(this);
    }
  }
  bool HasOneRef() const { return refs_ == 1; }

 protected:
  RefCounted() = default;
  ~RefCounted() = default;

 private:
  mutable int refs_ = 0;
};

template <typename T, typename... Args>
scoped_refptr<T> MakeRefCounted(Args&&... args) {
  return scoped_refptr<T>(new T(std::forward<Args>(args)...));
}

}
