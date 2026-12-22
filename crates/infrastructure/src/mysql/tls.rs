use mysql_async::SslOpts;
use query_pass_domain::profile::{ConnectionSettings, Tls};

/// `None` for a connection without encryption. The certificate must always be valid for the host
/// from the settings, also when the connection itself goes to the near end of a tunnel.
pub(super) fn options(settings: &ConnectionSettings) -> Option<SslOpts> {
    let options = match &settings.tls {
        Tls::Off => return None,
        Tls::Required => SslOpts::default(),
        Tls::RequiredWithCa(file) => SslOpts::default()
            .with_root_certs(vec![file.clone().into()])
            .with_disable_built_in_roots(true),
    };
    let host = settings.host.trim_matches(['[', ']']).to_owned();
    Some(options.with_danger_tls_hostname_override(Some(host)))
}
