use query_pass_domain::profile::ConnectionSettings;

const OPTIONS: [&str; 7] = [
    // Never ask: there is no terminal to answer in.
    "BatchMode=yes",
    "ExitOnForwardFailure=yes",
    "ConnectTimeout=10",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
    // A shared connection would outlive this process and ignore the options above.
    "ControlMaster=no",
    "ControlPath=none",
];

/// Arguments of `ssh` for a tunnel from `port` on this computer to the server. Host key checking
/// is left as the user has it.
pub(super) fn arguments(
    settings: &ConnectionSettings,
    destination: &str,
    port: u16,
) -> Vec<String> {
    let host = &settings.host;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.clone()
    };

    let mut arguments = vec![
        "-N".to_owned(),
        "-L".to_owned(),
        format!("127.0.0.1:{port}:{host}:{}", settings.port),
    ];
    for option in OPTIONS {
        arguments.extend(["-o".to_owned(), option.to_owned()]);
    }
    arguments.extend(["--".to_owned(), destination.to_owned()]);
    arguments
}
