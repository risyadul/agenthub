fn main() {
    clap::Command::new("agenthub")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Manage local agent harness configuration")
        .arg_required_else_help(true)
        .get_matches();
}
