// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_MOJO_SNAPSHOT_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_MOJO_SNAPSHOT_H_

#include <cstdint>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "chrome/browser/ardia/ac_cli_page_model.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size_f.h"
#include "ui/gfx/geometry/vector2d_f.h"

namespace content {
class WebContents;
}

namespace ardia {

struct MojoAxNodeData {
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
  int checked = -1;
  int expanded = -1;
  std::vector<int32_t> child_ids;
};

struct MojoDomNodeData {
  int32_t backend_node_id = 0;
  bool has_bounds = false;
  gfx::RectF bounds;
  bool has_client_rect = false;
  gfx::RectF client_rect;
  bool clickable = false;
  bool sensitive = false;
  std::string child_frame_token;
};

struct MojoFrameData {
  std::string frame_token;
  std::string parent_frame_token;
  int32_t owner_dom_node_id = 0;
  std::string document_url;
  gfx::SizeF frame_size;
  gfx::Vector2dF scroll_offset;
  bool classified = false;
  bool dom_truncated = false;
  bool ax_truncated = false;
  std::vector<MojoDomNodeData> dom_nodes;
  std::vector<MojoAxNodeData> ax_nodes;
};

struct MojoPageData {
  gfx::SizeF viewport;
  bool viewport_ok = false;
  bool frames_truncated = false;
  std::vector<MojoFrameData> frames;
};

struct MojoPlannedFrame {
  std::string token;
  int parent = -1;
  std::string local_root;
  std::string session;
  bool reachable = false;
};

struct MojoIngestState {
  std::vector<FrameRead> frames;
  std::map<std::string, DocRead> docs;
  gfx::SizeF viewport;
  bool viewport_ok = false;
  bool truncated = false;
  bool main_oversized = false;
  bool main_fallback = false;
  std::string oversize_error;
  size_t retained_dom_nodes = 0;
  size_t retained_ax_nodes = 0;
  size_t retained_ax_bytes = 0;
  std::set<std::string> seen_frames;
};

struct MojoSnapshotOutcome {
  enum class Status { kOk, kFallback, kError, kOversized };
  Status status = Status::kFallback;
  std::optional<PageModel> model;
  std::string error;
  bool failed_permanently = false;
};

using MojoSnapshotDone = base::OnceCallback<void(MojoSnapshotOutcome)>;

void IngestMojoPageData(const MojoPageData& page,
                        const std::vector<MojoPlannedFrame>& planned,
                        const std::set<std::string>& allowed_tokens,
                        bool is_main_widget,
                        MojoIngestState* state);

base::ScopedClosureRunner StartMojoPageSnapshot(
    content::WebContents* contents,
    std::vector<MojoPlannedFrame> planned,
    std::set<std::string> planned_tokens,
    double scale,
    MojoSnapshotDone done);

}

#endif
