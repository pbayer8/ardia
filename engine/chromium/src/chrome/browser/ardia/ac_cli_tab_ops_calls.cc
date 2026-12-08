// Copyright 2026 Ardia. Apache-2.0.

#include <cmath>
#include <cstdint>
#include <optional>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_screenshot_som.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "content/public/browser/web_contents.h"

namespace ardia {
namespace {

content::WebContents* TabFrom(const base::DictValue& args) {
  std::optional<int> tab = args.FindInt("tab");
  content::WebContents* contents = tab ? TabWithId(*tab) : nullptr;
  return contents && !contents->IsBeingDestroyed() ? contents : nullptr;
}

bool ReadOwner(const ArgsCall& call, TabOpArgs* args, std::string* error) {
  if (const base::Value* owner = call.args().Find("owner")) {
    if (!owner->is_string()) {
      *error = "bad owner";
      return false;
    }
    args->owner = owner->GetString();
    if (!args->owner.empty() && !ValidCliOwner(args->owner)) {
      *error = "bad owner";
      return false;
    }
  }
  if (const base::Value* allow = call.args().Find("allowFilePages")) {
    if (!allow->is_bool()) {
      *error = "allowFilePages must be true or false";
      return false;
    }
    args->allow_file_pages = allow->GetBool();
  } else {
    args->allow_file_pages = true;
  }
  return true;
}

bool ReadTarget(const ArgsCall& call, TabOpArgs* args, std::string* error) {
  if (const base::Value* ref = call.args().Find("ref")) {
    if (!ref->is_string() || ref->GetString().size() > 32) {
      *error = "bad ref";
      return false;
    }
    args->ref = ref->GetString();
  }
  const base::Value* xv = call.args().Find("x");
  const base::Value* yv = call.args().Find("y");
  if ((xv != nullptr) != (yv != nullptr)) {
    *error = "give both x and y";
    return false;
  }
  if (xv) {
    if (!(xv->is_int() || xv->is_double()) ||
        !(yv->is_int() || yv->is_double())) {
      *error = "x and y must be numbers";
      return false;
    }
    const double x = xv->GetDouble();
    const double y = yv->GetDouble();
    if (!std::isfinite(x) || !std::isfinite(y) || std::abs(x) > 1e6 ||
        std::abs(y) > 1e6) {
      *error = "that point is outside the page";
      return false;
    }
    args->point = gfx::PointF(x, y);
  }
  if (args->ref.empty() == !args->point.has_value()) {
    *error = "give a ref or a point (x, y), not both";
    return false;
  }
  return true;
}

bool ReadWholeSize(const base::Value* v, size_t min, size_t max, size_t* out) {
  if (!v || !(v->is_int() || v->is_double())) {
    return false;
  }
  const double number = v->GetDouble();
  if (!std::isfinite(number) || number != std::floor(number) ||
      number < static_cast<double>(min) || number > static_cast<double>(max)) {
    return false;
  }
  *out = static_cast<size_t>(number);
  return true;
}

bool ReadSnapshotOptions(const ArgsCall& call,
                         TabOpArgs* args,
                         std::string* error) {
  if (const base::Value* v = call.args().Find("maxRefs")) {
    if (!ReadWholeSize(v, 1, 2000, &args->max_refs)) {
      *error = "maxRefs must be 1 to 2000";
      return false;
    }
  }
  if (const base::Value* v = call.args().Find("maxTextBytes")) {
    if (!ReadWholeSize(v, 1024, 512 * 1024, &args->max_text)) {
      *error = "maxTextBytes must be 1024 to 524288";
      return false;
    }
  }
  if (const base::Value* since = call.args().Find("sinceGen")) {
    constexpr double kMaxGen = 9007199254740991.0;
    if (!(since->is_int() || since->is_double())) {
      *error = "sinceGen must be a non-negative whole number";
      return false;
    }
    const double number = since->GetDouble();
    if (!std::isfinite(number) || number < 0 || number > kMaxGen ||
        number != std::floor(number)) {
      *error = "sinceGen must be a non-negative whole number";
      return false;
    }
    args->since_gen = static_cast<uint64_t>(number);
  }
  if (const base::Value* v = call.args().Find("maxDeltaBytes")) {
    if (!ReadWholeSize(v, 4096, kMaxPageDeltaBytes, &args->max_delta_bytes)) {
      *error = "maxDeltaBytes must be 4096 to 262144";
      return false;
    }
  }
  const auto read_bool = [&](const char* key, bool* out) -> bool {
    if (const base::Value* v = call.args().Find(key)) {
      if (!v->is_bool()) {
        *error = std::string(key) + " must be true or false";
        return false;
      }
      *out = v->GetBool();
    }
    return true;
  };
  if (!read_bool("interactiveOnly", &args->interactive_only) ||
      !read_bool("wholePage", &args->whole_page) ||
      !read_bool("occlusion", &args->occlusion)) {
    return false;
  }
  return true;
}

}

base::ScopedClosureRunner RefreshScreenshotGeometry(
    content::WebContents* contents,
    const ScreenshotOptions& options,
    ScreenshotGeometryDone done) {
  TabOpArgs args;
  args.kind = TabOpKind::kSnapshot;
  args.owner = options.owner;
  args.ref = options.ref;
  args.interactive_only = true;
  args.occlusion = false;
  args.max_refs = 2000;
  args.max_text = 64 * 1024;
  args.allow_file_pages = options.allow_file_pages;
  args.geometry_only = true;
  base::WeakPtr<content::WebContents> weak_contents = contents->GetWeakPtr();
  return StartTabOpCallback(
      contents, std::move(args),
      base::BindOnce(
          [](base::WeakPtr<content::WebContents> contents, std::string ref,
             bool want_marks, ScreenshotGeometryDone done,
             base::expected<base::DictValue, std::string> outcome) {
            if (!outcome.has_value()) {
              return std::move(done).Run(base::unexpected(outcome.error()));
            }
            if (!contents || contents->IsBeingDestroyed()) {
              return std::move(done).Run(base::unexpected("the tab closed"));
            }
            const PageDeltaCache* cache =
                PageDeltaCache::FromWebContents(contents.get());
            const PageSnapshotRecord* latest =
                cache ? cache->latest_geometry() : nullptr;
            RefreshedScreenshotGeometry geo;
            geo.main_nav_seq = RefStore::MainNavSeqOf(contents.get());
            if (latest) {
              geo.viewport = latest->viewport;
            }
            if (!ref.empty()) {
              if (outcome->FindBool("refOffscreen").value_or(true)) {
                return std::move(done).Run(base::unexpected(
                    "ref is currently offscreen; scroll it into view"));
              }
              const base::DictValue* rb = outcome->FindDict("refBox");
              if (!rb) {
                return std::move(done).Run(base::unexpected(
                    "unknown or stale ref; take a new snapshot"));
              }
              const double rx = rb->FindDouble("x").value_or(0.0);
              const double ry = rb->FindDouble("y").value_or(0.0);
              const double rw = rb->FindDouble("width").value_or(0.0);
              const double rh = rb->FindDouble("height").value_or(0.0);
              if (rw <= 0.0 || rh <= 0.0) {
                return std::move(done).Run(base::unexpected(
                    "ref is currently offscreen; scroll it into view"));
              }
              geo.ref_box = gfx::RectF(static_cast<float>(rx),
                                       static_cast<float>(ry),
                                       static_cast<float>(rw),
                                       static_cast<float>(rh));
            }
            if (want_marks) {
              geo.som_items =
                  PageDeltaCache::LatestVisibleInteractiveOf(contents.get());
            }
            std::move(done).Run(std::move(geo));
          },
          weak_contents, options.ref, options.marks, std::move(done)));
}

}

AC_ARGS_CALL(ac_cli_snapshot) {
  ardia::Reply out = call.TakeReply();
  content::WebContents* contents = ardia::TabFrom(call.args());
  if (!contents) {
    return out.Error("no such tab");
  }
  ardia::TabOpArgs args;
  std::string error;
  if (!ardia::ReadOwner(call, &args, &error) ||
      !ardia::ReadSnapshotOptions(call, &args, &error)) {
    return out.Error(error);
  }
  args.kind = ardia::TabOpKind::kSnapshot;
  ardia::StartTabOp(contents, std::move(args), std::move(out));
}

AC_ARGS_CALL(ac_cli_page_delta) {
  ardia::Reply out = call.TakeReply();
  content::WebContents* contents = ardia::TabFrom(call.args());
  if (!contents) {
    return out.Error("no such tab");
  }
  ardia::TabOpArgs args;
  std::string error;
  if (!ardia::ReadOwner(call, &args, &error) ||
      !ardia::ReadSnapshotOptions(call, &args, &error)) {
    return out.Error(error);
  }
  args.kind = ardia::TabOpKind::kPageDelta;
  ardia::StartTabOp(contents, std::move(args), std::move(out));
}

AC_ARGS_CALL(ac_cli_hit_test) {
  ardia::Reply out = call.TakeReply();
  content::WebContents* contents = ardia::TabFrom(call.args());
  if (!contents) {
    return out.Error("no such tab");
  }
  ardia::TabOpArgs args;
  std::string error;
  if (!ardia::ReadOwner(call, &args, &error) ||
      !ardia::ReadTarget(call, &args, &error)) {
    return out.Error(error);
  }
  args.kind = ardia::TabOpKind::kHitTest;
  ardia::StartTabOp(contents, std::move(args), std::move(out));
}

AC_ARGS_CALL(ac_cli_click) {
  ardia::Reply out = call.TakeReply();
  content::WebContents* contents = ardia::TabFrom(call.args());
  if (!contents) {
    return out.Error("no such tab");
  }
  ardia::TabOpArgs args;
  std::string error;
  if (!ardia::ReadOwner(call, &args, &error) ||
      !ardia::ReadTarget(call, &args, &error)) {
    return out.Error(error);
  }
  args.kind = ardia::TabOpKind::kClick;
  args.force = call.Bool("force");
  const std::string button = call.String("button");
  if (!button.empty()) {
    if (button != "left" && button != "right" && button != "middle") {
      return out.Error("button must be left, right or middle");
    }
    args.button = button;
  }
  if (std::optional<int> count = call.args().FindInt("clickCount")) {
    if (*count < 1 || *count > 3) {
      return out.Error("clickCount must be 1 to 3");
    }
    args.click_count = *count;
  }
  if (std::optional<int> modifiers = call.args().FindInt("modifiers")) {
    if (*modifiers < 0 || *modifiers > 15) {
      return out.Error("modifiers must be 0 to 15");
    }
    args.modifiers = *modifiers;
  }
  ardia::StartTabOp(contents, std::move(args), std::move(out));
}
