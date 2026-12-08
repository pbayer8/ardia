#pragma once
#include <memory>
#include <type_traits>
#include <utility>
#include <vector>
#include "base/location.h"

namespace base {
enum class TaskPriority { USER_VISIBLE };
enum class TaskShutdownBehavior { SKIP_ON_SHUTDOWN };

struct TaskTraits {
  TaskPriority priority = TaskPriority::USER_VISIBLE;
  TaskShutdownBehavior shutdown = TaskShutdownBehavior::SKIP_ON_SHUTDOWN;
};

class ThreadPool {
 public:
  struct Pending {
    virtual ~Pending() = default;
    virtual void Run() = 0;
  };

  template <typename Task, typename Reply>
  struct PendingTask : Pending {
    PendingTask(Task task, Reply reply)
        : task(std::move(task)), reply(std::move(reply)) {}
    void Run() override {
      auto res = std::move(task)();
      std::move(reply)(std::move(res));
    }
    Task task;
    Reply reply;
  };

  static bool& defer() {
    static bool deferring = false;
    return deferring;
  }

  static std::vector<std::unique_ptr<Pending>>& pending() {
    static std::vector<std::unique_ptr<Pending>> tasks;
    return tasks;
  }

  static void RunPending() {
    auto tasks = std::move(pending());
    pending().clear();
    for (auto& task : tasks) {
      task->Run();
    }
  }

  template <typename Task, typename Reply>
  static void PostTaskAndReplyWithResult(const Location&,
                                         const TaskTraits&,
                                         Task&& task,
                                         Reply&& reply) {
    if (defer()) {
      pending().push_back(
          std::make_unique<PendingTask<std::decay_t<Task>, std::decay_t<Reply>>>(
              std::forward<Task>(task), std::forward<Reply>(reply)));
      return;
    }
    auto res = std::forward<Task>(task)();
    std::forward<Reply>(reply)(std::move(res));
  }
};
}
