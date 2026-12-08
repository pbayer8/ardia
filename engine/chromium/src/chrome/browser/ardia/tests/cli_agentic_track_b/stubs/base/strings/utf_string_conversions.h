#pragma once
#include <string>
#include <string_view>

namespace base {
inline std::string UTF16ToUTF8(std::u16string_view s) {
  std::string out;
  out.reserve(s.size());
  for (char16_t c : s) {
    out.push_back(c < 128 ? static_cast<char>(c) : '?');
  }
  return out;
}
inline std::u16string UTF8ToUTF16(std::string_view s) {
  std::u16string out;
  out.reserve(s.size());
  for (unsigned char c : s) {
    out.push_back(static_cast<char16_t>(c));
  }
  return out;
}
}
