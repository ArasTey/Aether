// Prints the option registry, or the environment it produces for the defaults, so both can
// be checked outside the application.
//
//   dump-schema            groups and fields as JSON (the interface tests load this)
//   dump-schema --env      KEY=VALUE lines for a first run
//   dump-schema --env k=v  the same, with overrides
//
// Values here are the engine defaults, not a user's saved settings.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some("--env") {
        let mut settings = std::collections::BTreeMap::new();
        for pair in &args[1..] {
            match pair.split_once('=') {
                Some((key, value)) => {
                    settings.insert(key.to_string(), value.to_string());
                }
                None => {
                    eprintln!("expected key=value, got {pair}");
                    std::process::exit(2);
                }
            }
        }
        match aether_client_lib::field_env(&settings) {
            Ok(vars) => {
                for (key, value) in vars {
                    println!("{key}={value}");
                }
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }

    let schema = serde_json::json!({
        "groups": aether_client_lib::field_groups(),
        "fields": aether_client_lib::field_list(),
    });
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
