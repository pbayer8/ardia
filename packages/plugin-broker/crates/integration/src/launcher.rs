use ardia_plugin_host::{ConfinePoint, Exit, Sandbox};

struct Confinement(Option<jail::StartedSignal>);

impl Sandbox for Confinement {
    fn confine(&mut self, point: &ConfinePoint<'_>) -> Result<(), String> {
        self.0
            .take()
            .ok_or("the host already confined itself")?
            .confine(point.kept_fds)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let exit = match args.get(1).map(String::as_str) {
        Some("exec") => match jail::exec_main(&args[2..]) {
            jail::ExecOutcome::Exit(code) => std::process::exit(code),
            jail::ExecOutcome::Host(handoff) => match handoff.entry {
                Some((_, fd)) => ardia_plugin_host::host::run_host_with_entry(
                    &handoff.args,
                    fd,
                    &mut Confinement(Some(handoff.started)),
                ),
                None => Exit::SandboxSetup,
            },
        },
        _ => Exit::Usage,
    };
    ardia_plugin_host::host::hard_exit(exit, "")
}
