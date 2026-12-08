#pragma once
#include <string_view>

class PrefService {
 public:
  bool remote_debugging_allowed = true;
  bool GetBoolean(std::string_view) const { return remote_debugging_allowed; }
};
