// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_MOJO_HIT_PROBE_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_MOJO_HIT_PROBE_H_

#include <cstdint>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/types/expected.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_page_signals.h"

namespace content {
class WebContents;
}

namespace ardia {

struct MojoHitAncestorData {
  int32_t backend_node_id = 0;
  std::string node_name;
  std::vector<std::string> click_types;
};

struct MojoHitProbeData {
  bool ok = false;
  std::string error;
  int32_t hit_backend_node_id = 0;
  std::string hit_frame_id;
  std::string hit_node_name;
  std::string owned_frame_id;
  bool has_target_result = false;
  bool occluded = false;
  bool target_found = false;
  std::vector<MojoHitAncestorData> ancestors;
};

base::expected<base::DictValue, std::string> BuildHitProbeDictFromMojo(
    const MojoHitProbeData& data,
    std::optional<int> target,
    bool hit_frame_inspectable,
    bool owned_frame_is_cross_process);

base::ScopedClosureRunner StartMojoHitProbe(
    content::WebContents* contents,
    double x,
    double y,
    std::optional<int> target,
    PageSignalReply reply,
    base::OnceClosure fallback);

base::ScopedClosureRunner StartHitProbeWithMojoFallback(
    content::WebContents* contents,
    double x,
    double y,
    std::optional<int> target,
    PageSignalReply reply,
    base::OnceCallback<base::ScopedClosureRunner(content::WebContents*,
                                                 double,
                                                 double,
                                                 std::optional<int>,
                                                 PageSignalReply)> start_cdp);

}

#endif
