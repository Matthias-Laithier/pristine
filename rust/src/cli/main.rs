use crate::catalog::check_listing::{render_checks_json, render_checks_text, select_entries};
use crate::catalog::guide::GUIDE;

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_ERRORS_FOUND: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INCOMPLETE_VERIFICATION: i32 = 3;

pub fn run(args: &[String]) -> i32 {
    if args.len() < 2 {
        eprintln!("pristine: missing subcommand");
        return EXIT_USAGE;
    }
    match args[1].as_str() {
        "--version" => {
            println!("pristine {}", env!("CARGO_PKG_VERSION"));
            EXIT_CLEAN
        }
        "guide" => {
            print!("{GUIDE}");
            EXIT_CLEAN
        }
        "checks" => {
            let mut json = false;
            let mut filters = Vec::new();
            for arg in &args[2..] {
                if arg == "--json" {
                    json = true;
                } else {
                    filters.push(arg.clone());
                }
            }
            let (entries, unknown) = select_entries(&filters);
            if !unknown.is_empty() {
                eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
                return EXIT_USAGE;
            }
            if json {
                println!("{}", render_checks_json(&entries));
            } else {
                println!("{}", render_checks_text(&entries));
            }
            EXIT_CLEAN
        }
        _ => EXIT_USAGE,
    }
}
