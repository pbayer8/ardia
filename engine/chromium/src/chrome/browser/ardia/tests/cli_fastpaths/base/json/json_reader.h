#pragma once
#include <cctype>
#include <charconv>
#include <cmath>
#include <limits>
#include <cstdlib>
#include <optional>
#include <string>
#include <string_view>
#include "base/values.h"

namespace base {

inline constexpr int JSON_PARSE_RFC = 0;

class JSONReader {
 public:
  static std::optional<Value> Read(std::string_view json, int = JSON_PARSE_RFC) {
    size_t i = 0;
    auto val = ParseValue(json, i);
    if (!val) return std::nullopt;
    SkipWs(json, i);
    if (i != json.size()) return std::nullopt;
    return val;
  }

  static std::optional<DictValue> ReadDict(std::string_view json, int flags = JSON_PARSE_RFC) {
    auto val = Read(json, flags);
    if (!val || !val->is_dict()) return std::nullopt;
    return std::move(val->GetDict());
  }

 private:
  static void SkipWs(std::string_view s, size_t& i) {
    while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\r' || s[i] == '\n')) ++i;
  }

  static std::optional<unsigned> ParseHex4(std::string_view s, size_t& i) {
    if (i + 4 > s.size()) return std::nullopt;
    unsigned cp = 0;
    for (int k = 0; k < 4; ++k) {
      char h = s[i++];
      cp <<= 4;
      if (h >= '0' && h <= '9') cp |= static_cast<unsigned>(h - '0');
      else if (h >= 'a' && h <= 'f') cp |= static_cast<unsigned>(h - 'a' + 10);
      else if (h >= 'A' && h <= 'F') cp |= static_cast<unsigned>(h - 'A' + 10);
      else return std::nullopt;
    }
    return cp;
  }

  static void AppendUtf8(unsigned cp, std::string& out) {
    if (cp < 0x80) {
      out.push_back(static_cast<char>(cp));
    } else if (cp < 0x800) {
      out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
      out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp < 0x10000) {
      out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
      out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
      out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else {
      out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
      out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
      out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
      out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
  }

  static std::optional<std::string> ParseString(std::string_view s, size_t& i) {
    if (i >= s.size() || s[i] != '"') return std::nullopt;
    ++i;
    std::string out;
    while (i < s.size()) {
      char c = s[i++];
      if (c == '"') return out;
      if (static_cast<unsigned char>(c) < 0x20) return std::nullopt;
      if (c != '\\') {
        out.push_back(c);
        continue;
      }
      if (i >= s.size()) return std::nullopt;
      char e = s[i++];
      if (e == '"' || e == '\\' || e == '/') out.push_back(e);
      else if (e == 'b') out.push_back('\b');
      else if (e == 'f') out.push_back('\f');
      else if (e == 'n') out.push_back('\n');
      else if (e == 'r') out.push_back('\r');
      else if (e == 't') out.push_back('\t');
      else if (e == 'u') {
        std::optional<unsigned> cp = ParseHex4(s, i);
        if (!cp || (*cp >= 0xDC00 && *cp <= 0xDFFF)) return std::nullopt;
        if (*cp >= 0xD800 && *cp <= 0xDBFF) {
          if (i + 2 > s.size() || s[i] != '\\' || s[i + 1] != 'u') return std::nullopt;
          i += 2;
          std::optional<unsigned> low = ParseHex4(s, i);
          if (!low || *low < 0xDC00 || *low > 0xDFFF) return std::nullopt;
          cp = 0x10000 + ((*cp - 0xD800) << 10) + (*low - 0xDC00);
        }
        AppendUtf8(*cp, out);
      } else return std::nullopt;
    }
    return std::nullopt;
  }

  static bool IsDigit(std::string_view s, size_t i) {
    return i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]));
  }

  static std::optional<Value> ParseNumber(std::string_view s, size_t& i) {
    const size_t start = i;
    if (s[i] == '-') ++i;
    if (!IsDigit(s, i)) return std::nullopt;
    if (s[i] == '0') {
      ++i;
      if (IsDigit(s, i)) return std::nullopt;
    } else {
      while (IsDigit(s, i)) ++i;
    }
    bool is_float = false;
    if (i < s.size() && s[i] == '.') {
      is_float = true;
      ++i;
      if (!IsDigit(s, i)) return std::nullopt;
      while (IsDigit(s, i)) ++i;
    }
    if (i < s.size() && (s[i] == 'e' || s[i] == 'E')) {
      is_float = true;
      ++i;
      if (i < s.size() && (s[i] == '+' || s[i] == '-')) ++i;
      if (!IsDigit(s, i)) return std::nullopt;
      while (IsDigit(s, i)) ++i;
    }
    const std::string tok(s.substr(start, i - start));
    if (!is_float) {
      long long whole = 0;
      auto [end, error] = std::from_chars(tok.data(), tok.data() + tok.size(), whole);
      if (error == std::errc() && end == tok.data() + tok.size() &&
          whole >= std::numeric_limits<int>::min() && whole <= std::numeric_limits<int>::max()) {
        return Value(static_cast<int>(whole));
      }
    }
    char* end = nullptr;
    const double number = std::strtod(tok.c_str(), &end);
    if (end != tok.c_str() + tok.size() || !std::isfinite(number)) return std::nullopt;
    return Value(number);
  }

  static std::optional<Value> ParseValue(std::string_view s, size_t& i) {
    SkipWs(s, i);
    if (i >= s.size()) return std::nullopt;
    char c = s[i];
    if (c == '"') {
      auto str = ParseString(s, i);
      return str ? std::optional<Value>(Value(std::move(*str))) : std::nullopt;
    }
    if (c == '{') {
      ++i;
      DictValue dict;
      SkipWs(s, i);
      if (i < s.size() && s[i] == '}') { ++i; return Value(std::move(dict)); }
      for (;;) {
        SkipWs(s, i);
        auto key = ParseString(s, i);
        if (!key) return std::nullopt;
        SkipWs(s, i);
        if (i >= s.size() || s[i] != ':') return std::nullopt;
        ++i;
        auto val = ParseValue(s, i);
        if (!val) return std::nullopt;
        dict.Set(*key, std::move(*val));
        SkipWs(s, i);
        if (i < s.size() && s[i] == ',') { ++i; continue; }
        if (i < s.size() && s[i] == '}') { ++i; return Value(std::move(dict)); }
        return std::nullopt;
      }
    }
    if (c == '[') {
      ++i;
      ListValue list;
      SkipWs(s, i);
      if (i < s.size() && s[i] == ']') { ++i; return Value(std::move(list)); }
      for (;;) {
        auto val = ParseValue(s, i);
        if (!val) return std::nullopt;
        list.Append(std::move(*val));
        SkipWs(s, i);
        if (i < s.size() && s[i] == ',') { ++i; continue; }
        if (i < s.size() && s[i] == ']') { ++i; return Value(std::move(list)); }
        return std::nullopt;
      }
    }
    if (s.substr(i, 4) == "true") { i += 4; return Value(true); }
    if (s.substr(i, 5) == "false") { i += 5; return Value(false); }
    if (s.substr(i, 4) == "null") { i += 4; return Value(); }
    if (c == '-' || std::isdigit(static_cast<unsigned char>(c))) {
      return ParseNumber(s, i);
    }
    return std::nullopt;
  }
};

}
