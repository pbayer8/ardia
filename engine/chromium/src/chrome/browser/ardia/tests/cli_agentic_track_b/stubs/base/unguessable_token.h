#pragma once
#include <atomic>
#include <string>

namespace base {
class UnguessableToken {
 public:
  UnguessableToken() = default;
  explicit UnguessableToken(std::string s) : value(std::move(s)) {}
  static UnguessableToken Create() {
    static std::atomic<int> next{1};
    return UnguessableToken("tok-" + std::to_string(next.fetch_add(1)));
  }
  std::string ToString() const { return value; }
  bool is_empty() const { return value.empty(); }
  std::string value;
};
}
