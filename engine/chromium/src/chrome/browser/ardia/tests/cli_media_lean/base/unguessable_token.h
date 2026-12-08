#pragma once
#include <string>

namespace base {
class UnguessableToken {
 public:
  UnguessableToken() = default;
  explicit UnguessableToken(std::string s) : s_(std::move(s)) {}
  std::string ToString() const { return s_; }
  bool is_empty() const { return s_.empty(); }
 private:
  std::string s_;
};
}
