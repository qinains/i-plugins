use lninl_memory::{
    BACKUP_LIMIT, LEDGER_LIMIT, Ledger,
    eval::{ANSWER_LIMIT, BATCH_LIMIT, CASE_FILE_LIMIT, EvalCase},
    export::export_selected_with_aliases,
    manifest, serve,
};
use std::{
    env,
    error::Error,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

const HELP: &str = "lninl-memory export BACKUP.json OUT.json [--claim ID]... [--suggestion ID]... [--alias ID]...\n\
lninl-memory review-add LEDGER.json CASE.json OUT.json\n\
lninl-memory eval LEDGER.json CASE_ID ANSWER.txt\n\
lninl-memory eval-batch LEDGER.json ANSWERS.json\n\
lninl-memory manifest LEDGER.json\n\
lninl-memory serve LEDGER.json";

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    if !path.metadata()?.is_file() {
        return Err("expected a regular input file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("input exceeds size limit".into());
    }
    Ok(bytes)
}

fn write_new(path: &str, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

fn load_ledger(path: &Path) -> Result<Ledger, Box<dyn Error>> {
    Ok(Ledger::from_slice(&read_file(path, LEDGER_LIMIT)?)?)
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), Box<dyn Error>> {
    let mut output = io::stdout().lock();
    serde_json::to_writer_pretty(&mut output, value)?;
    output.write_all(b"\n")?;
    Ok(())
}

fn run(args: &[String]) -> Result<bool, Box<dyn Error>> {
    match args {
        [sub, backup, out, selection @ ..] if sub == "export" && selection.len() % 2 == 0 => {
            let (mut claims, mut suggestions) = (Vec::new(), Vec::new());
            let mut aliases = Vec::new();
            for pair in selection.as_chunks::<2>().0 {
                match pair[0].as_str() {
                    "--claim" => claims.push(pair[1].clone()),
                    "--suggestion" => suggestions.push(pair[1].clone()),
                    "--alias" => aliases.push(pair[1].clone()),
                    _ => return Err(HELP.into()),
                }
            }
            let selection = export_selected_with_aliases(
                &read_file(Path::new(backup), BACKUP_LIMIT)?,
                &claims,
                &suggestions,
                &aliases,
            )?;
            write_new(out, &selection)?;
        }
        [sub, ledger, case, out] if sub == "review-add" => {
            let ledger = load_ledger(Path::new(ledger))?;
            let case = EvalCase::from_slice(&read_file(Path::new(case), CASE_FILE_LIMIT)?)?;
            write_new(out, &ledger.add_eval_case(case)?)?;
        }
        [sub, ledger, id, answer] if sub == "eval" => {
            let ledger = load_ledger(Path::new(ledger))?;
            let answer = read_file(Path::new(answer), ANSWER_LIMIT)?;
            let report = ledger.check_eval_case(id, std::str::from_utf8(&answer)?)?;
            print_json(&report)?;
            return Ok(report.passed);
        }
        [sub, ledger, answers] if sub == "eval-batch" => {
            let ledger = load_ledger(Path::new(ledger))?;
            let report = ledger.evaluate_batch(&read_file(Path::new(answers), BATCH_LIMIT)?)?;
            print_json(&report)?;
            return Ok(report.passed);
        }
        [sub, path] if sub == "manifest" => {
            let path = Path::new(path).canonicalize()?;
            load_ledger(&path)?;
            let binary = env::current_exe()?.canonicalize()?;
            let binary = binary.to_str().ok_or("worker path is not UTF-8")?;
            let path = path.to_str().ok_or("ledger path is not UTF-8")?;
            print_json(&manifest(binary, path))?;
        }
        [sub, path] if sub == "serve" => {
            let ledger = load_ledger(Path::new(path))?;
            serve(&ledger, io::stdin().lock(), io::stdout().lock())?;
        }
        [] => println!("{HELP}"),
        [arg] if arg == "--help" || arg == "-h" => println!("{HELP}"),
        _ => return Err(HELP.into()),
    }
    Ok(true)
}

fn main() {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => {}
        Ok(false) => std::process::exit(2),
        Err(error) => {
            eprintln!("lninl-memory: {error}");
            std::process::exit(1);
        }
    }
}
