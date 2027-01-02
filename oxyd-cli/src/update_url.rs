/// Akzeptiert ausschliesslich HTTP-Loopback-URLs ohne Zugangsdaten und mit
/// exakt dem erwarteten Pfad. Der Produktions-Updatepfad verwendet diese
/// Ausnahme nicht.
pub fn is_loopback_release(url: &str, expected_path: &str) -> bool {
    if !url.is_ascii()
        || !url
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
    {
        return false;
    }
    let rest = &url[7..];
    let Some(path_start) = rest.find('/') else {
        return false;
    };
    let authority = &rest[..path_start];
    let path = &rest[path_start..];
    if authority.contains('@') {
        return false;
    }
    let Some((host, port)) = authority.rsplit_once(':') else {
        return false;
    };
    if host != "127.0.0.1" && !host.eq_ignore_ascii_case("localhost") {
        return false;
    }
    if port.is_empty() || port.parse::<u16>().is_err() {
        return false;
    }
    path == expected_path
}
