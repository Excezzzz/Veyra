pub(crate) fn requires_reveal(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or("");
    matches!(
        name.as_str(),
        ".env"
            | ".htpasswd"
            | ".netrc"
            | ".pgpass"
            | ".npmrc"
            | "shadow"
            | "passwd"
            | "kubeconfig"
            | "identity"
            | "auth.json"
            | "redis.acl"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
    ) || name.starts_with(".env.")
        || matches!(
            name.rsplit('.').next().unwrap_or(""),
            "key"
                | "pem"
                | "p12"
                | "pfx"
                | "kdbx"
                | "jks"
                | "ovpn"
                | "db"
                | "sqlite"
                | "sqlite3"
                | "dump"
                | "sql"
        )
        || (matches!(
            stem,
            "secret"
                | "secrets"
                | "password"
                | "passwords"
                | "token"
                | "credentials"
                | "cookies"
                | "client_secret"
                | "api_key"
                | "access_key"
        ) && (stem == name
            || matches!(
                name.rsplit('.').next().unwrap_or(""),
                "json" | "yaml" | "yml" | "toml" | "txt" | "csv" | "ini" | "conf"
            )))
}
pub(crate) fn sensitive_text(raw: &str) -> bool {
    static CREDENTIAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
        r"(?i)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|age-secret-key-|",
        r"\b(?:github_pat_|gh[pousr]_|glpat-|xox[baprs]-|xapp-|sk_live_|sk-proj-)[a-z0-9_-]{6,}|",
        r"\bAKIA[A-Z0-9]{16}\b|\beyJ[\w-]{6,}\.[\w-]+\.[\w-]+|",
        r"\b(?:postgres(?:ql)?|mysql|redis|https?)://[^\s/@:]+:[^\s/@]+@|vless://|",
        r"\b(?:bearer\s+[\w+/.-]{6,}|basic\s+[a-z0-9+/]{12,}={0,2})|set-cookie:\s*\S+=\S+"
    )).unwrap()
    });
    static FIELD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r#"(?i)\b(?:[a-z0-9]+[_-])*(?:password|passwd|passphrase|api[_-]?key|secret|token|access[_-]?key|private[_-]?key|authorization|client-key-data)["']?\s*[:=]\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([^\s,;"'{}]+))"#).unwrap()
    });
    CREDENTIAL.is_match(raw)
        || FIELD.captures_iter(raw).any(|c| {
            if let Some(value) = c.get(1).or_else(|| c.get(2)) {
                return !(value.as_str().starts_with("${") && value.as_str().ends_with('}'));
            }
            let value = &c[3];
            !value.starts_with(['<', '='])
                && !value.starts_with("&str")
                && !value.contains('(')
                && !matches!(
                    value,
                    "String" | "str" | "string" | "None" | "null" | "true" | "false" | "undefined"
                )
                && !value.starts_with("process.env.")
                && !value.starts_with("os.environ")
        })
}
