// SPDX-License-Identifier: GPL-3.0-or-later

//! MySQL databases: which names Ochre creates and drops, what `SHOW
//! DATABASES` lists, and the `.env` lines a project pastes to reach one.

/// MySQL's own schemas: never created, dropped or listed as the user's.
pub const SYSTEM_SCHEMAS: [&str; 4] = ["information_schema", "mysql", "performance_schema", "sys"];

/// Why a name is refused: the `reason` of `db_name_invalid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    /// Only `a-z`, `0-9` and `_`.
    Characters,
    /// 1 to 64 characters.
    Length,
    /// One of [`SYSTEM_SCHEMAS`].
    System,
}

impl NameProblem {
    pub fn code(self) -> &'static str {
        match self {
            NameProblem::Characters => "characters",
            NameProblem::Length => "length",
            NameProblem::System => "system",
        }
    }
}

/// A name that needs no quoting beyond backticks and means the same on every
/// file system MySQL stores it on.
pub fn check_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() || name.len() > 64 {
        return Err(NameProblem::Length);
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(NameProblem::Characters);
    }
    if SYSTEM_SCHEMAS.contains(&name) {
        return Err(NameProblem::System);
    }
    Ok(())
}

/// The user's databases in `mysql --batch --skip-column-names` output of
/// `SHOW DATABASES`, sorted.
pub fn user_databases(output: &str) -> Vec<String> {
    let mut names: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !SYSTEM_SCHEMAS.contains(name))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

/// What a Laravel project's `.env` needs for `database` on a MySQL slot that
/// listens on `port`.
pub fn env_lines(port: u16, database: &str) -> Vec<String> {
    vec![
        "DB_CONNECTION=mysql".to_owned(),
        "DB_HOST=127.0.0.1".to_owned(),
        format!("DB_PORT={port}"),
        format!("DB_DATABASE={database}"),
        "DB_USERNAME=root".to_owned(),
        "DB_PASSWORD=".to_owned(),
    ]
}

/// A database client `ochre db open` starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbClient {
    HeidiSql,
    Dbeaver,
    TablePlus,
}

impl DbClient {
    /// In the order `ochre db open` tries them.
    pub const ALL: [DbClient; 3] = [DbClient::HeidiSql, DbClient::Dbeaver, DbClient::TablePlus];

    pub fn name(self) -> &'static str {
        match self {
            DbClient::HeidiSql => "HeidiSQL",
            DbClient::Dbeaver => "DBeaver",
            DbClient::TablePlus => "TablePlus",
        }
    }

    /// Its name in App Paths.
    pub fn exe(self) -> &'static str {
        match self {
            DbClient::HeidiSql => "heidisql.exe",
            DbClient::Dbeaver => "dbeaver.exe",
            DbClient::TablePlus => "TablePlus.exe",
        }
    }

    /// Where its installer puts it, under Program Files or, for a
    /// per-user install, under the local app data folder.
    pub fn folders(self) -> &'static [&'static str] {
        match self {
            DbClient::HeidiSql => &[r"HeidiSQL\heidisql.exe"],
            DbClient::Dbeaver => &[r"DBeaver\dbeaver.exe"],
            DbClient::TablePlus => &[
                r"TablePlus\TablePlus.exe",
                r"Programs\TablePlus\TablePlus.exe",
            ],
        }
    }

    /// Its command line, quoted as the client reads it, that opens
    /// `database` on `port` as root; empty for a client whose command line
    /// cannot (TablePlus), which then only starts.
    pub fn args(self, port: u16, database: &str) -> Vec<String> {
        match self {
            // HeidiSQL wants a value holding a dot in double quotes.
            DbClient::HeidiSql => vec![
                "--nettype=0".to_owned(),
                "--host=\"127.0.0.1\"".to_owned(),
                format!("--port={port}"),
                "--user=root".to_owned(),
                "--password=".to_owned(),
                format!("--databases={database}"),
            ],
            DbClient::Dbeaver => vec![
                "-con".to_owned(),
                format!(
                    "\"driver=mysql|host=127.0.0.1|port={port}|database={database}|user=root|password=|name=ochre-{database}|connect=true\""
                ),
            ],
            DbClient::TablePlus => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_lowercase_letters_digits_and_underscores() {
        assert_eq!(check_name("shop_2"), Ok(()));
        assert_eq!(check_name(&"a".repeat(64)), Ok(()));
        assert_eq!(check_name(""), Err(NameProblem::Length));
        assert_eq!(check_name(&"a".repeat(65)), Err(NameProblem::Length));
        for bad in ["Shop", "shop-2", "shop 2", "shop`", "shop;drop", "café"] {
            assert_eq!(check_name(bad), Err(NameProblem::Characters), "{bad}");
        }
        assert_eq!(check_name("mysql"), Err(NameProblem::System));
        assert_eq!(check_name("sys"), Err(NameProblem::System));
    }

    #[test]
    fn system_schemas_are_not_the_users() {
        let output = "information_schema\r\nmysql\r\nshop\r\nperformance_schema\r\nblog\r\nsys\r\n";
        assert_eq!(user_databases(output), ["blog", "shop"]);
        assert!(user_databases("").is_empty());
    }

    #[test]
    fn env_lines_for_laravel() {
        assert_eq!(
            env_lines(15306, "shop"),
            [
                "DB_CONNECTION=mysql",
                "DB_HOST=127.0.0.1",
                "DB_PORT=15306",
                "DB_DATABASE=shop",
                "DB_USERNAME=root",
                "DB_PASSWORD=",
            ]
        );
    }

    #[test]
    fn clients_open_the_database_where_their_command_line_allows() {
        assert_eq!(
            DbClient::HeidiSql.args(15306, "shop"),
            [
                "--nettype=0",
                "--host=\"127.0.0.1\"",
                "--port=15306",
                "--user=root",
                "--password=",
                "--databases=shop",
            ]
        );
        assert_eq!(
            DbClient::Dbeaver.args(15306, "shop")[1],
            "\"driver=mysql|host=127.0.0.1|port=15306|database=shop|user=root|password=|name=ochre-shop|connect=true\""
        );
        assert!(DbClient::TablePlus.args(15306, "shop").is_empty());
    }
}
