//! Starting `pg_dump`, `pg_restore` and `psql`.

use crate::common::errors::DomainError;

/// `program` connected to `database_url`, with the password in the environment:
/// every user of the machine can read the arguments of a process.
pub fn pg_tool(program: &str, database_url: &str) -> Result<tokio::process::Command, DomainError> {
    // Neither message names the address, it may hold the password.
    let bad = |what: &str| DomainError::internal_error("Database", format!("{what} in the URL"));
    let mut url = url::Url::parse(database_url).map_err(|e| bad(&format!("{e}")))?;
    // `me:secret@db` parses too, with `me` as the scheme, and a `#` in the
    // password makes the rest of it a fragment.
    if !matches!(url.scheme(), "postgres" | "postgresql") || url.fragment().is_some() {
        return Err(bad("no postgres scheme, or a bare `#`,"));
    }
    let mut password = url.password().map(str::to_owned);
    if password.is_some() {
        url.set_password(None).map_err(|()| bad("no host"))?;
    }
    // `?password=` is allowed too, and wins. The rest stays as it is written:
    // libpq does not read `+` as a space.
    if let Some(query) = url.query().map(str::to_owned) {
        let (secret, rest): (Vec<&str>, Vec<&str>) = query.split('&').partition(|p| is_password(p));
        if let Some(last) = secret.last() {
            password = Some(last.split_once('=').map_or("", |(_, v)| v).to_owned());
            let rest = rest.join("&");
            url.set_query((!rest.is_empty()).then_some(rest.as_str()));
        }
    }
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(["--dbname", url.as_str()]);
    if let Some(password) = password {
        let password = percent_encoding::percent_decode_str(&password)
            .decode_utf8()
            .map_err(|_| bad("password is not UTF-8"))?;
        cmd.env("PGPASSWORD", password.as_ref());
    }
    Ok(cmd)
}

/// Is this query part the password, however its name is written?
fn is_password(part: &str) -> bool {
    let key = part.split('=').next().unwrap_or(part);
    percent_encoding::percent_decode_str(key).eq(*b"password")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address was an argument as it is, password included.
    #[test]
    fn the_password_is_not_an_argument() {
        for (url, shown, password) in [
            (
                "postgres://me:s3%40cret%2F@db:5432/app?sslmode=require",
                "postgres://me@db:5432/app?sslmode=require",
                Some("s3@cret/"),
            ),
            (
                "postgres://me:old@db/app?password=s3cret&options=-c%20a%3Db",
                "postgres://me@db/app?options=-c%20a%3Db",
                Some("s3cret"),
            ),
            (
                "postgres://me@[::1]:5432/app?pass%77ord=s3cret",
                "postgres://me@[::1]:5432/app",
                Some("s3cret"),
            ),
            ("postgres://me@db/app", "postgres://me@db/app", None),
            (
                "postgres:///app?host=/run/postgresql",
                "postgres:///app?host=/run/postgresql",
                None,
            ),
        ] {
            let cmd = pg_tool("pg_dump", url).unwrap();
            let args: Vec<_> = cmd.as_std().get_args().collect();
            assert_eq!(args, ["--dbname", shown]);
            let env = cmd.as_std().get_envs().find(|(k, _)| *k == "PGPASSWORD");
            assert_eq!(env.and_then(|(_, v)| v?.to_str()), password);
        }
        for url in ["me:s3cret@db", "postgres://me:12#s3cret@db/app"] {
            let error = pg_tool("pg_dump", url).unwrap_err().to_string();
            assert!(!error.contains("s3cret"), "{error}");
        }
    }
}
