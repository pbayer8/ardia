// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_PAGE_SCRIPT_ID_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_PAGE_SCRIPT_ID_H_

#include <cstdint>
#include <optional>
#include <string>

#include "base/types/expected.h"
#include "base/values.h"

namespace ardia {

inline constexpr char kPageScriptDocumentChanged[] =
    "ardia: the page's document changed since documentId was read";

inline base::expected<base::DictValue, std::string> PageScriptIdReply(
    const std::optional<std::string>& document_id,
    std::optional<int32_t> script_id,
    const std::string* expected_document_id) {
  if (expected_document_id &&
      (!document_id || *document_id != *expected_document_id)) {
    return base::unexpected(kPageScriptDocumentChanged);
  }
  base::DictValue out;
  if (document_id) {
    out.Set("documentId", *document_id);
  } else {
    out.Set("documentId", base::Value());
  }
  if (document_id && script_id && *script_id > 0) {
    out.Set("scriptId", std::to_string(*script_id));
  } else {
    out.Set("scriptId", base::Value());
  }
  return out;
}

}

#endif
