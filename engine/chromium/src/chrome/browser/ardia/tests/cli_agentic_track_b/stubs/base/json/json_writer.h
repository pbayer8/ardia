#pragma once
#include <optional>
#include <string>
#include "base/values.h"

namespace base {

inline void AppendJsonString(std::string_view s, std::string* out) {
  out->push_back('"');
  for (char c : s) {
    if (c == '"' || c == '\\') {
      out->push_back('\\');
      out->push_back(c);
    } else if (c == '\n') {
      out->append("\\n");
    } else if (c == '\r') {
      out->append("\\r");
    } else if (c == '\t') {
      out->append("\\t");
    } else {
      out->push_back(c);
    }
  }
  out->push_back('"');
}

inline void SerializeJsonValue(const Value& v, std::string* out);

inline void SerializeJsonDict(const DictValue& d, std::string* out) {
  out->push_back('{');
  bool first = true;
  for (const auto& [k, v] : d) {
    if (!first) out->push_back(',');
    first = false;
    AppendJsonString(k, out);
    out->push_back(':');
    SerializeJsonValue(v, out);
  }
  out->push_back('}');
}

inline void SerializeJsonList(const ListValue& l, std::string* out) {
  out->push_back('[');
  bool first = true;
  for (const Value& v : l) {
    if (!first) out->push_back(',');
    first = false;
    SerializeJsonValue(v, out);
  }
  out->push_back(']');
}

inline void SerializeJsonValue(const Value& v, std::string* out) {
  if (v.is_bool()) {
    out->append(v.GetBool() ? "true" : "false");
  } else if (v.is_int()) {
    out->append(std::to_string(v.GetInt()));
  } else if (v.is_double()) {
    out->append(std::to_string(v.GetDouble()));
  } else if (v.is_string()) {
    AppendJsonString(v.GetString(), out);
  } else if (v.is_dict()) {
    SerializeJsonDict(v.GetDict(), out);
  } else if (v.is_list()) {
    SerializeJsonList(v.GetList(), out);
  } else {
    out->append("null");
  }
}

inline std::optional<std::string> WriteJson(const DictValue& d) {
  std::string out;
  SerializeJsonDict(d, &out);
  return out;
}

inline std::optional<std::string> WriteJson(const Value& v) {
  std::string out;
  SerializeJsonValue(v, &out);
  return out;
}

}
