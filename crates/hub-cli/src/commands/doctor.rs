use hub_core::{
    doctor::{inspect, Report},
    HostPaths,
};

pub fn run(paths: Option<&HostPaths>, json: bool) -> u8 {
    let report = paths.map_or_else(Report::unsafe_paths, inspect);
    let clean = report.clean();
    if json {
        println!(
            "{}",
            serde_json::json!({"clean":clean,"diagnostics":report.diagnostics})
        );
    } else {
        for diagnostic in report.diagnostics {
            let level = if diagnostic.hint { "hint" } else { "warning" };
            println!(
                "{level} [{}] {} — {}",
                diagnostic.code, diagnostic.source, diagnostic.message
            );
        }
        if clean {
            println!("No problems found.");
        }
    }
    if clean {
        0
    } else {
        2
    }
}
