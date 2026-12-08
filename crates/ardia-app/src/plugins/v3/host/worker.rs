use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ardia_shell::{
    DirectorySource, HostEmitter, HostModule, RuntimeConfig, ShellRuntime, Signature,
};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{PluginCtx, STOPPED, number_arg, text_arg};
use crate::plugins::v3::manifest::valid_entry;

pub const MODULE: &str = "ardia/worker";
pub const SELF_MODULE: &str = "ardia/worker/self";
pub const MAX_WORKERS: usize = 8;
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
pub const LOAD_TIMEOUT: Duration = Duration::from_secs(10);
pub const STOP_TIMEOUT: Duration = Duration::from_secs(2);

struct Worker {
    runtime: ShellRuntime,
    inbox: HostEmitter,
}

#[derive(Default)]
struct Book {
    live: HashMap<u64, Worker>,
    starting: usize,
}

#[derive(Default)]
struct Workers {
    next: AtomicU64,
    book: Mutex<Book>,
}

impl Workers {
    fn reserve(&self) -> bool {
        let mut book = self.book.lock();
        if book.live.len() + book.starting >= MAX_WORKERS {
            return false;
        }
        book.starting += 1;
        true
    }

    fn settle(
        &self,
        started: Option<(u64, Worker)>,
        alive: impl FnOnce() -> bool,
    ) -> Option<Worker> {
        let mut book = self.book.lock();
        book.starting = book.starting.saturating_sub(1);
        let (id, worker) = started?;
        if !alive() {
            return Some(worker);
        }
        book.live.insert(id, worker);
        None
    }

    fn stop(&self, id: u64) -> bool {
        let worker = self.book.lock().live.remove(&id);
        match worker {
            Some(worker) => {
                worker.runtime.shutdown(STOP_TIMEOUT);
                true
            }
            None => false,
        }
    }

    fn stop_all(&self) {
        let all: Vec<Worker> = self
            .book
            .lock()
            .live
            .drain()
            .map(|(_, worker)| worker)
            .collect();
        for worker in all {
            worker.runtime.shutdown(STOP_TIMEOUT);
        }
    }
}

fn checked_message(value: Option<&Value>) -> Result<Value, String> {
    let value = value.cloned().unwrap_or(Value::Null);
    let size = serde_json::to_vec(&value)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if size > MAX_MESSAGE_BYTES {
        return Err(format!(
            "a worker message is at most {} KB",
            MAX_MESSAGE_BYTES / 1024
        ));
    }
    Ok(value)
}

fn self_module(ctx: &Arc<PluginCtx>, id: u64) -> HostModule {
    let parent = Arc::downgrade(ctx);
    HostModule::new(SELF_MODULE)
        .doc("Inside a worker: talks to the plugin that started it.")
        .sync_fn(
            "post",
            Signature::new().param("data", "unknown").returns("boolean"),
            move |args| {
                let data = checked_message(args.first())?;
                let delivered = parent.upgrade().is_some_and(|ctx| {
                    ctx.emit(MODULE, "message", &json!({ "id": id, "data": data }))
                });
                Ok(Value::Bool(delivered))
            },
        )
        .event("message", "unknown")
}

fn launch(ctx: &Arc<PluginCtx>, id: u64, entry: &str) -> Result<Worker, String> {
    let mut config = RuntimeConfig::new(Arc::new(DirectorySource::new(ctx.dir.clone())))
        .host_module(self_module(ctx, id));
    config.thread_name = format!("ardia-plugin-worker-{}", ctx.id);
    let runtime = ShellRuntime::spawn(config).map_err(|error| error.message)?;
    if let Err(error) = runtime.load_blocking(entry, LOAD_TIMEOUT) {
        runtime.shutdown(STOP_TIMEOUT);
        return Err(format!("the worker didn't load: {}", error.message));
    }
    let Some(inbox) = runtime.emitter(SELF_MODULE, "message") else {
        runtime.shutdown(STOP_TIMEOUT);
        return Err("the worker has no inbox".into());
    };
    Ok(Worker { runtime, inbox })
}

fn start(ctx: &Arc<PluginCtx>, workers: &Arc<Workers>, args: &[Value]) -> Result<Value, String> {
    if !ctx.alive() {
        return Err(STOPPED.into());
    }
    let entry = text_arg(args, 0, "module")?;
    if !valid_entry(&entry) {
        return Err(
            "module must be a relative .ts, .tsx, .js or .jsx path inside the plugin".into(),
        );
    }
    if !workers.reserve() {
        return Err(format!("a plugin runs at most {MAX_WORKERS} workers"));
    }
    let id = workers.next.fetch_add(1, Ordering::Relaxed) + 1;
    let worker = match launch(ctx, id, &entry) {
        Ok(worker) => worker,
        Err(problem) => {
            workers.settle(None, || false);
            return Err(problem);
        }
    };
    if let Some(refused) = workers.settle(Some((id, worker)), || ctx.alive()) {
        refused.runtime.shutdown(STOP_TIMEOUT);
        return Err(STOPPED.into());
    }
    ardia_telemetry::plugins_v3::note(ardia_telemetry::plugins_v3::Event::WorkerStarted);
    Ok(json!({ "id": id }))
}

pub fn module(ctx: &Arc<PluginCtx>) -> HostModule {
    let workers = Arc::new(Workers::default());
    {
        let workers = Arc::clone(&workers);
        ctx.teardown.on_close(Box::new(move || {
            workers.stop_all();
        }));
    }
    let start_ctx = Arc::clone(ctx);
    let start_workers = Arc::clone(&workers);
    let post_workers = Arc::clone(&workers);
    let stop_ctx = Arc::clone(ctx);
    let stop_workers = Arc::clone(&workers);
    HostModule::new(MODULE)
        .doc("Runs a module on its own thread and VM, with messages both ways.")
        .async_fn(
            "start",
            Signature::new()
                .param("module", "string")
                .returns("{ id: number }"),
            move |args, responder| {
                let workers = Arc::clone(&start_workers);
                start_ctx.io(responder, move |ctx| start(ctx, &workers, &args));
            },
        )
        .sync_fn(
            "post",
            Signature::new()
                .param("id", "number")
                .param("data", "unknown")
                .returns("boolean"),
            move |args| {
                let id = number_arg(&args, 0, "id")?;
                let data = checked_message(args.get(1))?;
                let book = post_workers.book.lock();
                let worker = book
                    .live
                    .get(&id)
                    .ok_or_else(|| format!("there's no worker {id}"))?;
                Ok(Value::Bool(worker.inbox.emit(&data)))
            },
        )
        .async_fn(
            "terminate",
            Signature::new().param("id", "number").returns("boolean"),
            move |args, responder| {
                let workers = Arc::clone(&stop_workers);
                stop_ctx.io(responder, move |_| {
                    Ok(Value::Bool(workers.stop(number_arg(&args, 0, "id")?)))
                });
            },
        )
        .event("message", "{ id: number; data: unknown }")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_workers_hold_their_slot_and_a_failed_start_gives_it_back() {
        let workers = Workers::default();
        for _ in 0..MAX_WORKERS {
            assert!(workers.reserve());
        }
        assert!(
            !workers.reserve(),
            "starts still loading count against the cap"
        );
        assert!(workers.settle(None, || true).is_none());
        assert!(workers.reserve(), "a failed start frees its slot");
        assert_eq!(workers.book.lock().starting, MAX_WORKERS);
    }
}
