// Copyright 2026 Ardia. Apache-2.0.

#pragma once
#include <cstdint>
#include <functional>
#include <string>
#include <vector>
#include "base/functional/callback.h"
#include "third_party/blink/public/mojom/widget/platform_widget.mojom.h"

namespace content {

class RenderWidgetHost {
 public:
  using ArdiaPageSnapshotCallback =
      base::OnceCallback<void(blink::mojom::ArdiaPageSnapshotPtr)>;
  using ArdiaHitProbeCallback =
      base::OnceCallback<void(blink::mojom::ArdiaHitProbeResultPtr)>;

  std::function<void(int32_t,
                     uint32_t,
                     uint32_t,
                     uint32_t,
                     const std::vector<std::string>&,
                     ArdiaPageSnapshotCallback)>
      snapshot_handler;
  std::function<void(double, double, int32_t, bool, int32_t, ArdiaHitProbeCallback)>
      hit_probe_handler;

  virtual ~RenderWidgetHost() = default;

  virtual void CaptureArdiaPageSnapshot(
      int32_t excluded_script_id,
      uint32_t max_frames,
      uint32_t max_dom_nodes,
      uint32_t max_ax_nodes,
      const std::vector<std::string>& allowed_frame_tokens,
      ArdiaPageSnapshotCallback callback) {
    if (snapshot_handler) {
      snapshot_handler(excluded_script_id, max_frames, max_dom_nodes,
                       max_ax_nodes, allowed_frame_tokens, std::move(callback));
    } else {
      std::move(callback).Run(nullptr);
    }
  }

  virtual void RunArdiaHitProbe(double x,
                                double y,
                                int32_t target_backend_node_id,
                                bool has_target,
                                int32_t excluded_script_id,
                                ArdiaHitProbeCallback callback) {
    if (hit_probe_handler) {
      hit_probe_handler(x, y, target_backend_node_id, has_target,
                        excluded_script_id, std::move(callback));
    } else {
      std::move(callback).Run(nullptr);
    }
  }
};

}
