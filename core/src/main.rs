//! `aurioun` command line. Every command is a thin call into `Engine`, the same type the
//! management API uses.

use aurioun::config::{self, Config};
use aurioun::engine::Engine;
use aurioun::{api, CoreError};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const USAGE: &str = "\
aurioun - Aurioun Core One

USAGE: aurioun [--root DIR] [--config FILE] <command> [args]

Requests
  ask <text...>                    understand, plan, run and verify a request
  invoke <capability> <json> [--component ID]
  remember <text...>               add a note to memory
  recall <query...>                search memory

Components
  components                       list installed components
  component <id>                   show one component and its manifest
  install <dir> [--activate]       install a component version from a directory
  activate <id> <version>          switch the active version
  rollback <id>                    return to the previously active version
  remove <id> <version>            delete an inactive version
  enable <id> | disable <id>
  load <id> | unload <id>          (only meaningful with a running server)
  diagnose                         start, load and health-check every component
  approvals                        writing actions waiting for approval
  approve <id> | reject <id>       run or drop a pending action
  feedback queue [--json]          pending reader corrections
  feedback verify <id> --reason R  mark a correction verified (or --actor NAME)
  feedback reject <id> --reason R  mark a correction rejected
  feedback promote --since DATE    promote verified corrections to a new package version
  events [n]                       last events from components (needs a running server
                                   for live sources; shows this process's otherwise)

Language model (optional; see docs/LANGUAGE_MODELS.md)
  models                           catalog, what fits this machine, chosen and active model
  models pull [auto|<id>]          download + verify a model and its runtime (default auto)
  models use <auto|none|<id>>      choose the model in config/aurioun.json
  models remove <id>               delete a downloaded model (not the active one)

System
  serve [--port N]                 run the management + capability API on 127.0.0.1
  mcp                              run as a Model Context Protocol server on stdio
                                   (for agent hosts such as Hermes Agent; read-only tools)
  status | hardware | config       print runtime state, hardware, effective config
  version
";

fn fail(e: CoreError) -> ! {
    println!("{}", serde_json::to_string_pretty(&json!({"error": e.to_json()})).unwrap());
    std::process::exit(match e.code {
        aurioun::ErrorCode::BadRequest | aurioun::ErrorCode::InvalidInput => 2,
        _ => 1,
    });
}

fn print(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn need<'a>(args: &'a [String], i: usize, what: &str) -> &'a str {
    args.get(i).map(String::as_str).unwrap_or_else(|| {
        eprintln!("missing {what}\n\n{USAGE}");
        std::process::exit(2)
    })
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut root: Option<PathBuf> = None;
    let mut cfg_file: Option<PathBuf> = None;
    while let Some(first) = args.first() {
        match first.as_str() {
            "--root" if args.len() > 1 => {
                root = Some(PathBuf::from(&args[1]));
                args.drain(..2);
            }
            "--config" if args.len() > 1 => {
                cfg_file = Some(PathBuf::from(&args[1]));
                args.drain(..2);
            }
            _ => break,
        }
    }
    let Some(cmd) = args.first().cloned() else {
        print!("{USAGE}");
        return;
    };
    if cmd == "version" || cmd == "--version" {
        println!("aurioun {} (ACP v{})", aurioun::CORE_VERSION, aurioun::PROTOCOL_VERSION);
        return;
    }
    if cmd == "help" || cmd == "--help" || cmd == "-h" {
        print!("{USAGE}");
        return;
    }
    if cmd == "hardware" {
        print(&aurioun::hw::report());
        return;
    }
    let root = root
        .or_else(|| std::env::var_os("AURIOUN_ROOT").map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok().and_then(|d| config::find_root(&d)))
        .or_else(|| std::env::current_exe().ok().and_then(|e| config::find_root(e.parent()?)))
        .unwrap_or_else(|| PathBuf::from("."));
    let cfg = Config::load(&root, cfg_file.as_deref()).unwrap_or_else(|e| fail(e));
    for w in config::net_warnings(&cfg.permissions.net) {
        eprintln!("{w}");
    }
    let engine = Arc::new(Engine::new(cfg.clone()).unwrap_or_else(|e| fail(e)));
    engine.attach();
    let rest = &args[1..];
    let joined = rest.join(" ");
    let ok = |r: Result<Value, CoreError>| print(&r.unwrap_or_else(|e| fail(e)));
    match cmd.as_str() {
        "ask" => {
            let v = engine.ask(&joined);
            print(&v);
            engine.shutdown();
        }
        "invoke" => {
            let cap = need(rest, 0, "capability");
            let input: Value = serde_json::from_str(need(rest, 1, "input JSON"))
                .unwrap_or_else(|e| fail(CoreError::new(aurioun::ErrorCode::BadRequest, format!("input is not JSON: {e}"))));
            let comp = rest.iter().position(|a| a == "--component").and_then(|i| rest.get(i + 1)).map(String::as_str);
            let r = engine.invoke(cap, &input, comp);
            engine.shutdown();
            ok(r);
        }
        "remember" => ok(engine.remember(&joined)),
        "recall" => ok(engine.recall(&joined, 5)),
        "components" => print(&engine.components()),
        "component" => ok(engine.component(need(rest, 0, "id"))),
        "install" => ok(engine.install(Path::new(need(rest, 0, "directory")), rest.iter().any(|a| a == "--activate"))),
        "activate" => ok(engine.activate(need(rest, 0, "id"), need(rest, 1, "version"))),
        "rollback" => ok(engine.rollback(need(rest, 0, "id"))),
        "remove" => ok(engine.remove(need(rest, 0, "id"), need(rest, 1, "version"))),
        "enable" => ok(engine.set_enabled(need(rest, 0, "id"), true)),
        "disable" => ok(engine.set_enabled(need(rest, 0, "id"), false)),
        "load" => {
            let r = engine.load(need(rest, 0, "id"));
            engine.shutdown();
            ok(r);
        }
        "unload" => ok(engine.unload(need(rest, 0, "id"))),
        "diagnose" => print(&engine.diagnose()),
        "approvals" => print(&engine.approvals()),
        "approve" => {
            let r = engine.approve(need(rest, 0, "approval id"));
            engine.shutdown();
            ok(r);
        }
        "reject" => ok(engine.reject(need(rest, 0, "approval id"))),
        "feedback" => {
            let flag = |name: &str| -> Option<String> {
                rest.iter().position(|a| a == name).and_then(|i| rest.get(i + 1)).cloned()
            };
            match rest.first().map(String::as_str) {
                Some("queue") => ok(engine.feedback_queue()),
                Some("verify") => {
                    let id = need(rest, 1, "feedback id");
                    let reason = flag("--reason").unwrap_or_else(|| {
                        eprintln!("missing --reason <text>\n\n{USAGE}");
                        std::process::exit(2);
                    });
                    let actor = flag("--actor").unwrap_or_else(|| "operator".into());
                    ok(engine.feedback_verify(id, &reason, &actor))
                }
                Some("reject") => {
                    let id = need(rest, 1, "feedback id");
                    let reason = flag("--reason").unwrap_or_else(|| {
                        eprintln!("missing --reason <text>\n\n{USAGE}");
                        std::process::exit(2);
                    });
                    let actor = flag("--actor").unwrap_or_else(|| "operator".into());
                    ok(engine.feedback_reject(id, &reason, &actor))
                }
                Some("promote") => {
                    let since = flag("--since").unwrap_or_else(|| {
                        eprintln!("missing --since <date>\n\n{USAGE}");
                        std::process::exit(2);
                    });
                    let actor = flag("--actor").unwrap_or_else(|| "operator".into());
                    ok(engine.feedback_promote(&since, &actor))
                }
                Some(other) => {
                    eprintln!("unknown feedback command '{other}'\n\n{USAGE}");
                    std::process::exit(2);
                }
                None => {
                    eprintln!("missing feedback subcommand\n\n{USAGE}");
                    std::process::exit(2);
                }
            }
        }
        "events" => print(&engine.events(rest.first().and_then(|n| n.parse().ok()).unwrap_or(20))),
        "models" => match rest.first().map(String::as_str) {
            None | Some("list") => ok(engine.models()),
            Some("pull") => {
                let id = rest.get(1).map(String::as_str).unwrap_or("auto");
                ok(engine.models_pull(id, &mut |m: &str| eprintln!("{m}")))
            }
            Some("use") => ok(engine.models_use(need(rest, 1, "model id, auto or none"))),
            Some("remove") => ok(engine.models_remove(need(rest, 1, "model id"))),
            Some(other) => {
                eprintln!("unknown models command '{other}'\n\n{USAGE}");
                std::process::exit(2);
            }
        },
        "mcp" => {
            engine.supervisor.start_sweeper();
            aurioun::mcp::serve_stdio(&engine);
        }
        "status" => print(&engine.status()),
        "config" => print(&engine.config_json()),
        "serve" => {
            let port = rest
                .iter()
                .position(|a| a == "--port")
                .and_then(|i| rest.get(i + 1))
                .and_then(|p| p.parse().ok())
                .unwrap_or(cfg.api_port);
            engine.supervisor.start_sweeper();
            let started = engine.start_persistent();
            if started.as_array().is_some_and(|a| !a.is_empty()) {
                eprintln!("persistent components: {started}");
            }
            let r = api::serve(engine, port, |p| {
                // One machine-readable line so scripts know the API is up.
                println!("{}", json!({"listening": format!("http://127.0.0.1:{p}"), "pid": std::process::id()}));
            });
            if let Err(e) = r {
                fail(e);
            }
        }
        other => {
            eprintln!("unknown command '{other}'\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}
