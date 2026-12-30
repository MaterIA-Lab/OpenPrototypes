//! Command line driver. Every command has a machine-readable form (`--json`).
mod ast; mod elf; mod ir; mod kernel; mod opt; mod parse; mod prove; mod sema; mod vec; mod x64;
use ast::Diag;
use std::process::exit;

const STD: &str = include_str!("../../std/core.opt");
const HELP: &str = "optimal: compiler for the Optimal language (stage 0)

  optimal build FILE.opt [-o OUT] [--json]   compile to a static Linux x86-64 executable
  optimal run   FILE.opt                     compile and run
  optimal check FILE.opt [--json]            type-check and prove; report the pending checks
  optimal ir    FILE.opt                     print the optimised intermediate representation

  --no-vec   disable the loop vectoriser (for measurements and for finding compiler bugs)
";
fn js(s: &str) -> String { let mut o = String::from("\""); for c in s.chars() { match c { '"' => o += "\\\"", '\\' => o += "\\\\", '\n' => o += "\\n", c if (c as u32) < 32 => o += &format!("\\u{:04x}", c as u32), c => o.push(c) } } o + "\"" }

fn fail(file: &str, ds: &[Diag], json: bool) -> ! {
    if json {
        let v: Vec<String> = ds.iter().map(|d| format!("{{\"code\":{},\"file\":{},\"line\":{},\"col\":{},\"message\":{},\"notes\":[{}]}}", js(d.code), js(file), d.pos.line, d.pos.col, js(&d.msg), d.notes.iter().map(|n| js(n)).collect::<Vec<_>>().join(","))).collect();
        println!("{{\"ok\":false,\"errors\":[{}]}}", v.join(","));
    } else { for d in ds { eprintln!("{file}:{}:{}: {}: {}", d.pos.line, d.pos.col, d.code, d.msg); for n in &d.notes { eprintln!("    {n}"); } } }
    exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let pos: Vec<&String> = { let mut v = vec![]; let mut i = 0; while i < args.len() { if args[i] == "-o" { i += 2; continue; } if !args[i].starts_with("--") { v.push(&args[i]); } i += 1; } v };
    if pos.len() != 2 || !["build", "run", "check", "ir"].contains(&pos[0].as_str()) { eprint!("{HELP}"); exit(2); }
    let (cmd, file) = (pos[0].as_str(), pos[1].as_str());
    let src = std::fs::read_to_string(file).unwrap_or_else(|e| { eprintln!("{file}: {e}"); exit(2) });
    let mut prog = ast::Program::default();
    if let Err(d) = parse::Parser::parse(STD, true, &mut prog) { fail("std/core.opt", &[d], json); }
    if let Err(d) = parse::Parser::parse(&src, false, &mut prog) { fail(file, &[d], json); }
    let mut m = sema::lower(&prog).unwrap_or_else(|e| fail(file, &e, json));
    let report = |sep: &str| {
        let mut out = vec![];
        for r in m.report.iter().filter(|r| !r.std) {
            if json { out.push(format!("{{\"name\":{},\"proved\":{},\"trivial\":{},\"pending\":[{}]}}", js(&r.name), r.proved, r.trivial, r.pending.iter().map(|(p, w)| format!("{{\"line\":{},\"col\":{},\"what\":{}}}", p.line, p.col, js(w))).collect::<Vec<_>>().join(","))); }
            else { out.push(format!("{:<20} {:>4} proved  {:>4} trivial  {:>4} checked at run time", r.name, r.proved, r.trivial, r.pending.len())); for (p, w) in &r.pending { out.push(format!("    {}:{}: {w}", p.line, p.col)); } }
        }
        out.join(sep)
    };
    if cmd == "check" { if json { println!("{{\"ok\":true,\"functions\":[{}]}}", report(",")); } else { println!("{}", report("\n")); } return; }
    let main = prog.fns.iter().position(|f| f.name == "main" && !f.std);
    let Some(main) = main else { fail(file, &[Diag { code: "E-MAIN", pos: ast::Pos { line: 1, col: 1 }, msg: "no `main` function".into(), notes: vec![] }], json) };
    let mf = &prog.fns[main];
    if !mf.params.is_empty() || !mf.requires.is_empty() || mf.ret.as_ref().is_none_or(|t| t.p != ast::P::I32) { fail(file, &[Diag { code: "E-MAIN", pos: mf.pos, msg: "`main` must be `fn main() -> i32` without `requires`".into(), notes: vec![] }], json); }
    opt::run(&mut m.fns, !args.iter().any(|a| a == "--no-vec"));
    if cmd == "ir" { for f in &m.fns { if !matches!(f.blocks[0].term, ir::Term::Dead) { print!("{}", f.dump()); } } return; }
    let msgs: Vec<String> = m.traps.iter().map(|t| format!("trap: {} failed at {}:{}:{}\n", t.what, if t.std { "std/core.opt" } else { file }, t.pos.line, t.pos.col)).collect();
    let img = elf::image(&x64::module(&m.fns, main, &msgs, &m.strs));
    let out = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| if cmd == "run" { format!("{}/optimal-run-{}", std::env::temp_dir().display(), std::process::id()) } else { file.trim_end_matches(".opt").to_string() });
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = std::fs::write(&out, &img).and_then(|_| std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))) { eprintln!("{out}: {e}"); exit(2); }
    if cmd == "run" {
        let st = std::process::Command::new(&out).status(); let _ = std::fs::remove_file(&out);
        use std::os::unix::process::ExitStatusExt;
        match st { Ok(s) => exit(s.code().unwrap_or_else(|| { eprintln!("killed by signal {}", s.signal().unwrap_or(0)); 128 })), Err(e) => { eprintln!("{e}"); exit(2) } }
    }
    if json { println!("{{\"ok\":true,\"output\":{},\"bytes\":{},\"functions\":[{}]}}", js(&out), img.len(), report(",")); }
}
