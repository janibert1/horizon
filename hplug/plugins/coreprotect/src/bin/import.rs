use hplug_plugin_coreprotect::import;
fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() < 2 || args.len() > 4 {
        eprintln!(
            "Usage: coreprotect-import SOURCE.db DESTINATION.db [batch=5000] [max-chunks=0]\nUse a frozen cutover snapshot. SOURCE is read-only; resume by repeating the command."
        );
        std::process::exit(2);
    }
    let n = |i: usize, default: usize| -> usize {
        args.get(i)
            .map_or(Ok(default), |v| v.parse())
            .unwrap_or_else(|_| {
                eprintln!("invalid positive integer");
                std::process::exit(2)
            })
    };
    match import::copy(
        std::path::Path::new(&args[0]),
        std::path::Path::new(&args[1]),
        n(2, 5000),
        n(3, 0),
    ) {
        Ok(p) => println!(
            "rows={} chunks={} complete={}",
            p.rows, p.chunks, p.complete
        ),
        Err(e) => {
            eprintln!("import failed: {e}");
            std::process::exit(1)
        }
    }
}
