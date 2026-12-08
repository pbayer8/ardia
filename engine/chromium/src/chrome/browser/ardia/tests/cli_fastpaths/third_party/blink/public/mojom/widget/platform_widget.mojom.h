// Copyright 2026 Ardia. Apache-2.0.

#pragma once
#include <cstdint>
#include <memory>
#include <string>
#include <vector>
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size_f.h"
#include "ui/gfx/geometry/vector2d_f.h"

namespace blink::mojom {

struct ArdiaSnapshotAxNode {
  int32_t node_id = 0;
  int32_t parent_id = 0;
  int32_t backend_dom_node_id = 0;
  bool ignored = false;
  std::string role;
  std::string name;
  std::string value;
  std::string url;
  bool editable = false;
  bool disabled = false;
  bool focused = false;
  bool modal = false;
  int8_t checked = -1;
  int8_t expanded = -1;
  std::vector<int32_t> child_ids;
};

struct ArdiaSnapshotDomNode {
  int32_t backend_node_id = 0;
  bool has_bounds = false;
  gfx::RectF bounds;
  bool has_client_rect = false;
  gfx::RectF client_rect;
  bool clickable = false;
  bool sensitive = false;
  std::string child_frame_token;
};

struct ArdiaFrameSnapshot {
  std::string frame_token;
  std::string parent_frame_token;
  int32_t owner_dom_node_id = 0;
  std::string document_url;
  gfx::SizeF frame_size;
  gfx::Vector2dF scroll_offset;
  bool classified = false;
  bool dom_truncated = false;
  bool ax_truncated = false;
  std::vector<std::unique_ptr<ArdiaSnapshotDomNode>> dom_nodes;
  std::vector<std::unique_ptr<ArdiaSnapshotAxNode>> ax_nodes;
};

struct ArdiaPageSnapshot {
  gfx::SizeF viewport;
  bool viewport_ok = false;
  bool frames_truncated = false;
  std::vector<std::unique_ptr<ArdiaFrameSnapshot>> frames;
};

using ArdiaPageSnapshotPtr = std::unique_ptr<ArdiaPageSnapshot>;

struct ArdiaHitAncestor {
  int32_t backend_node_id = 0;
  std::string node_name;
  std::vector<std::string> click_types;
};

struct ArdiaHitProbeResult {
  bool ok = false;
  std::string error;
  int32_t hit_backend_node_id = 0;
  std::string hit_frame_id;
  std::string hit_node_name;
  std::string owned_frame_id;
  bool has_target_result = false;
  bool occluded = false;
  bool target_found = false;
  std::vector<std::unique_ptr<ArdiaHitAncestor>> ancestors;
};

using ArdiaHitProbeResultPtr = std::unique_ptr<ArdiaHitProbeResult>;

}
