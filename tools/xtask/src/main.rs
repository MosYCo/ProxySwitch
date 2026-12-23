fn main() {
    if let Err(error) = backswitch_tools::cli::run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
