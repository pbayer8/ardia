// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_token_command.h"

#include <utility>

#include "base/json/json_reader.h"
#include "base/json/json_writer.h"

namespace ardia {

std::optional<base::DictValue> ReadTokenCommand(std::string_view message) {
  std::optional<base::Value> parsed =
      base::JSONReader::Read(message, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return std::nullopt;
  }
  return std::move(parsed->GetDict());
}

std::optional<std::string> CanonicalTokenCommand(
    const base::DictValue& command) {
  std::optional<std::string> canonical = base::WriteJson(command);
  if (!canonical || canonical->empty()) {
    return std::nullopt;
  }
  return canonical;
}

}
