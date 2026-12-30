use clap::Parser;
use md5::{Digest, Md5};
use sha2::Sha256;
use std::{
    env,
    ffi::OsString,
    fs, io,
    net::{Ipv4Addr, Ipv6Addr},
    path::PathBuf,
    str::FromStr,
};
use subtle::ConstantTimeEq;

pub const VERSION: &str = match option_env!("YUCHA_BUILD_VERSION") {
    Some(v) => v,
    None => "0.0.0-dev.1",
};
pub fn title() -> &'static str {
    if VERSION.contains('-') {
        "Yucha Server dev"
    } else {
        "Yucha Server"
    }
}

const ENV_KEYS: &[&str] = &[
    "PASSWORD",
    "SALT",
    "PORT",
    "IPV4_ONLY",
    "IPV6_ONLY",
    "INTERFACE_IPV4",
    "INTERFACE_IPV6",
    "TLS",
    "REQUIRE_TLS",
    "ISOLATE_ROOMS",
    "DISABLE_READY",
    "DISABLE_CHAT",
    "MAX_CHAT_MESSAGE_LENGTH",
    "MAX_USERNAME_LENGTH",
    "MOTD",
    "MOTD_FILE",
    "PERSISTENT",
    "ROOMS_DB_FILE",
    "PERMANENT_ROOMS_FILE",
    "STATS",
    "STATS_DB_FILE",
    "MAX_CONNECTIONS",
    "MAX_PER_IP",
];

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(result, "{b:02x}").unwrap();
    }
    result
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

#[derive(Parser)]
#[command(name = title(), version = VERSION, about = "Playback synchronization for Yucha and Syncplay")]
pub struct Cli {
    /// Listening TCP port [default: 8999]
    #[arg(long)]
    port: Option<u16>,
    #[arg(long, conflicts_with = "ipv6_only")]
    ipv4_only: bool,
    #[arg(long)]
    ipv6_only: bool,
    /// IPv4 bind address [default: 0.0.0.0]
    #[arg(long)]
    interface_ipv4: Option<Ipv4Addr>,
    /// IPv6 bind address [default: ::]
    #[arg(long)]
    interface_ipv6: Option<Ipv6Addr>,
    /// Directory with cert.pem, privkey.pem and optional chain.pem
    #[arg(long)]
    tls: Option<PathBuf>,
    /// Reject plaintext logins, including old clients without STARTTLS support
    #[arg(long)]
    require_tls: bool,
    #[arg(long)]
    password: Option<String>,
    /// Secret salt for managed rooms. Keep stable across restarts
    #[arg(long)]
    salt: Option<String>,
    #[arg(long)]
    isolate_rooms: bool,
    #[arg(long)]
    disable_ready: bool,
    #[arg(long)]
    disable_chat: bool,
    /// Maximum chat message length [default: 150]
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=2000))]
    max_chat_message_length: Option<u16>,
    /// Maximum username length [default: 16]
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=64))]
    max_username_length: Option<u16>,
    /// Inline welcome message template
    #[arg(long, conflicts_with = "motd_file")]
    motd: Option<String>,
    #[arg(long)]
    motd_file: Option<PathBuf>,
    #[arg(long)]
    rooms_db_file: Option<PathBuf>,
    #[arg(long)]
    permanent_rooms_file: Option<PathBuf>,
    #[arg(long)]
    stats_db_file: Option<PathBuf>,
    /// Total open connections, including handshakes [default: 128]
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=1024))]
    max_connections: Option<u16>,
    /// Per IPv4 address or IPv6 /64 [default: 16]
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=128))]
    max_per_ip: Option<u16>,
}

pub struct Options {
    pub port: u16,
    pub ipv4_only: bool,
    pub ipv6_only: bool,
    pub interface_ipv4: Ipv4Addr,
    pub interface_ipv6: Ipv6Addr,
    pub tls: Option<PathBuf>,
    pub require_tls: bool,
    pub isolate_rooms: bool,
    pub disable_ready: bool,
    pub disable_chat: bool,
    pub max_chat_message_length: u16,
    pub max_username_length: u16,
    pub rooms_db_file: Option<PathBuf>,
    pub permanent_rooms_file: Option<PathBuf>,
    pub stats_db_file: Option<PathBuf>,
    pub max_connections: u16,
    pub max_per_ip: u16,
}

pub struct Config {
    pub opts: Options,
    password: Option<String>,
    pub salt: String,
    pub motd: String,
}

impl Config {
    pub fn load(cli: Cli) -> io::Result<Self> {
        Self::load_with(cli, |name| env::var_os(name))
    }

    fn load_with(cli: Cli, get: impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let (prefix, other) = if VERSION.contains('-') {
            ("YUCHA_DEV_", "YUCHA_")
        } else {
            ("YUCHA_", "YUCHA_DEV_")
        };
        if ENV_KEYS
            .iter()
            .any(|name| get(&format!("{other}{name}")).is_some())
        {
            return Err(io::Error::other(format!(
                "YS039 Server channel mismatch. Use {prefix}* environment variables with a dedicated data volume."
            )));
        }
        let secret = |name: &str| match get(&format!("{prefix}{name}")) {
            None => Ok(None),
            Some(raw) => match raw.into_string() {
                Ok(value) if value.is_empty() => Err(io::Error::other("YS040 Empty server secret")),
                Ok(value) => Ok(Some(value)),
                Err(_) => Err(io::Error::other("YS002 Invalid secret encoding")),
            },
        };
        let invalid = |name: &str| {
            io::Error::other(format!(
                "YS041 Invalid configuration value for {prefix}{name}"
            ))
        };
        let env_str = |name: &str| -> io::Result<Option<String>> {
            match get(&format!("{prefix}{name}")) {
                None => Ok(None),
                Some(raw) => raw.into_string().map(Some).map_err(|_| invalid(name)),
            }
        };
        let env_bool = |name: &str| -> io::Result<Option<bool>> {
            match env_str(name)? {
                None => Ok(None),
                Some(v) if v.trim().is_empty() => Ok(None),
                Some(v) => parse_bool(&v).map(Some).ok_or_else(|| invalid(name)),
            }
        };
        let env_path = |name: &str| -> io::Result<Option<PathBuf>> {
            match env_str(name)? {
                None => Ok(None),
                Some(v) if v.trim().is_empty() => Ok(None),
                Some(v) => Ok(Some(PathBuf::from(v.trim()))),
            }
        };
        let env_parsed =
            |name: &str, range: std::ops::RangeInclusive<u16>| -> io::Result<Option<u16>> {
                match env_str(name)? {
                    None => Ok(None),
                    Some(v) if v.trim().is_empty() => Ok(None),
                    Some(v) => v
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|n| range.contains(n))
                        .map(Some)
                        .ok_or_else(|| invalid(name)),
                }
            };
        let env_addr = |name: &str| -> io::Result<Option<String>> {
            match env_str(name)? {
                None => Ok(None),
                Some(v) if v.trim().is_empty() => Ok(None),
                Some(v) => Ok(Some(v.trim().to_owned())),
            }
        };

        let password = match cli.password {
            Some(v) if v.is_empty() => return Err(io::Error::other("YS040 Empty server secret")),
            Some(v) => Some(v),
            None => secret("PASSWORD")?,
        }
        .map(|v| hex(&Md5::digest(v.as_bytes())));
        let salt = match match cli.salt {
            Some(v) if v.is_empty() => return Err(io::Error::other("YS040 Empty server secret")),
            Some(v) => Some(v),
            None => secret("SALT")?,
        } {
            Some(s) => s,
            None => {
                let mut bytes = [0; 32];
                getrandom::fill(&mut bytes)
                    .map_err(|_| io::Error::other("YS003 Entropy unavailable"))?;
                eprintln!("No salt configured. Managed room names will change on restart.");
                hex(&bytes)
            }
        };

        let port = match cli.port {
            Some(p) => p,
            None => env_parsed("PORT", 0..=u16::MAX)?.unwrap_or(8999),
        };
        let ipv4_only = cli.ipv4_only || env_bool("IPV4_ONLY")?.unwrap_or(false);
        let ipv6_only = cli.ipv6_only || env_bool("IPV6_ONLY")?.unwrap_or(false);
        if ipv4_only && ipv6_only {
            return Err(io::Error::other(
                "YS041 Conflicting IPv4-only and IPv6-only settings",
            ));
        }
        let interface_ipv4 = match cli.interface_ipv4 {
            Some(addr) => addr,
            None => match env_addr("INTERFACE_IPV4")? {
                Some(raw) => Ipv4Addr::from_str(&raw).map_err(|_| invalid("INTERFACE_IPV4"))?,
                None => Ipv4Addr::UNSPECIFIED,
            },
        };
        let interface_ipv6 = match cli.interface_ipv6 {
            Some(addr) => addr,
            None => match env_addr("INTERFACE_IPV6")? {
                Some(raw) => Ipv6Addr::from_str(&raw).map_err(|_| invalid("INTERFACE_IPV6"))?,
                None => Ipv6Addr::UNSPECIFIED,
            },
        };
        let tls = match cli.tls {
            Some(path) => Some(path),
            None => match env_str("TLS")? {
                None => None,
                Some(v) if v.trim().is_empty() => None,
                Some(v) => match parse_bool(&v) {
                    Some(false) => None,
                    Some(true) => Some(PathBuf::from("/tls")),
                    None => Some(PathBuf::from(v.trim())),
                },
            },
        };
        let require_tls = cli.require_tls || env_bool("REQUIRE_TLS")?.unwrap_or(false);
        if require_tls && tls.is_none() {
            return Err(io::Error::other(
                "YS041 REQUIRE_TLS requires TLS to be enabled",
            ));
        }
        let isolate_rooms = cli.isolate_rooms || env_bool("ISOLATE_ROOMS")?.unwrap_or(false);
        let disable_ready = cli.disable_ready || env_bool("DISABLE_READY")?.unwrap_or(false);
        let disable_chat = cli.disable_chat || env_bool("DISABLE_CHAT")?.unwrap_or(false);
        let max_chat_message_length = match cli.max_chat_message_length {
            Some(n) => n,
            None => env_parsed("MAX_CHAT_MESSAGE_LENGTH", 1..=2000)?.unwrap_or(150),
        };
        let max_username_length = match cli.max_username_length {
            Some(n) => n,
            None => env_parsed("MAX_USERNAME_LENGTH", 1..=64)?.unwrap_or(16),
        };
        let max_connections = match cli.max_connections {
            Some(n) => n,
            None => env_parsed("MAX_CONNECTIONS", 1..=1024)?.unwrap_or(128),
        };
        let max_per_ip = match cli.max_per_ip {
            Some(n) => n,
            None => env_parsed("MAX_PER_IP", 1..=128)?.unwrap_or(16),
        };

        let rooms_db_file = match cli.rooms_db_file {
            Some(path) => Some(path),
            None => match env_path("ROOMS_DB_FILE")? {
                Some(path) => Some(path),
                None => env_bool("PERSISTENT")?
                    .filter(|&on| on)
                    .map(|_| PathBuf::from("rooms.sqlite")),
            },
        };
        let permanent_rooms_file = match cli.permanent_rooms_file {
            Some(path) => Some(path),
            None => env_path("PERMANENT_ROOMS_FILE")?,
        };
        let stats_db_file = match cli.stats_db_file {
            Some(path) => Some(path),
            None => match env_path("STATS_DB_FILE")? {
                Some(path) => Some(path),
                None => env_bool("STATS")?
                    .filter(|&on| on)
                    .map(|_| PathBuf::from("stats.sqlite")),
            },
        };

        let motd = if let Some(text) = cli.motd {
            text
        } else if let Some(path) = cli.motd_file {
            fs::read_to_string(path).map_err(|_| io::Error::other("YS004 Cannot read MOTD"))?
        } else {
            let env_motd = env_str("MOTD")?.filter(|v| !v.is_empty());
            let env_file = env_path("MOTD_FILE")?;
            match (env_motd, env_file) {
                (Some(_), Some(_)) => {
                    return Err(io::Error::other(
                        "YS041 Conflicting MOTD and MOTD_FILE settings",
                    ));
                }
                (Some(text), None) => text,
                (None, Some(path)) => fs::read_to_string(path)
                    .map_err(|_| io::Error::other("YS004 Cannot read MOTD"))?,
                (None, None) => String::new(),
            }
        };
        if motd.len() > 10_000 {
            return Err(io::Error::other("YS005 MOTD exceeds 10000 bytes"));
        }

        let opts = Options {
            port,
            ipv4_only,
            ipv6_only,
            interface_ipv4,
            interface_ipv6,
            tls,
            require_tls,
            isolate_rooms,
            disable_ready,
            disable_chat,
            max_chat_message_length,
            max_username_length,
            rooms_db_file,
            permanent_rooms_file,
            stats_db_file,
            max_connections,
            max_per_ip,
        };
        Ok(Self {
            opts,
            password,
            salt: hex(&Sha256::digest(salt.as_bytes())),
            motd,
        })
    }

    pub fn authorized(&self, password: Option<&str>) -> bool {
        self.password.as_ref().is_none_or(|expected| {
            let Some(password) = password else {
                return false;
            };

            bool::from(expected.as_bytes().ct_eq(password.as_bytes()))
        })
    }
}

pub fn managed(name: &str) -> Option<(&str, &str)> {
    let (base, code) = name.strip_prefix('+')?.rsplit_once(':')?;
    (code.len() == 12 && code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .then_some((base, code))
}

pub fn room_code(base: &str, salt: &str, password: &str) -> String {
    let provisional = hex(&Sha256::digest(format!("{base}{salt}").as_bytes()));
    let hash = sha1::Sha1::digest(format!("{provisional}{salt}{password}").as_bytes());
    hex(&hash[..6]).to_ascii_uppercase()
}

pub fn valid_controller_password(password: &str) -> bool {
    password.len() == 10
        && password.bytes().enumerate().all(|(i, c)| match i {
            0 | 1 => c.is_ascii_uppercase(),
            2 | 6 => c == b'-',
            _ => c.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn prefix() -> &'static str {
        if VERSION.contains('-') {
            "YUCHA_DEV_"
        } else {
            "YUCHA_"
        }
    }

    fn other_prefix() -> &'static str {
        if VERSION.contains('-') {
            "YUCHA_"
        } else {
            "YUCHA_DEV_"
        }
    }

    fn load_env(args: &[&str], vars: &[(&str, &str)]) -> io::Result<Config> {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        let cli = Cli::try_parse_from(args).unwrap();
        Config::load_with(cli, |name| map.get(name).cloned())
    }

    #[test]
    fn empty_cli_secrets_are_rejected() {
        let err = load_env(&["yucha-server", "--password", ""], &[])
            .err()
            .unwrap();
        assert!(err.to_string().contains("YS040"), "{err}");

        let err = load_env(&["yucha-server", "--salt", ""], &[])
            .err()
            .unwrap();
        assert!(err.to_string().contains("YS040"), "{err}");
    }

    #[test]
    fn env_toggles_paths_and_inline_motd_work() {
        let p = prefix();
        let cfg = load_env(
            &["yucha-server"],
            &[
                (&format!("{p}PASSWORD"), "secret"),
                (&format!("{p}SALT"), "stable-salt"),
                (&format!("{p}MOTD"), "Привет, $username!"),
                (&format!("{p}ISOLATE_ROOMS"), "ON"),
                (&format!("{p}PERSISTENT"), "on"),
                (&format!("{p}STATS"), "yes"),
                (&format!("{p}TLS"), "OFF"),
                (&format!("{p}PORT"), "9001"),
                (&format!("{p}MAX_CONNECTIONS"), "256"),
                (&format!("{p}MAX_PER_IP"), "32"),
                (&format!("{p}DISABLE_CHAT"), "1"),
                (&format!("{p}DISABLE_READY"), "false"),
            ],
        )
        .unwrap();
        assert!(cfg.authorized(Some(&hex(&Md5::digest(b"secret")))));
        assert_eq!(cfg.motd, "Привет, $username!");
        assert!(cfg.opts.isolate_rooms);
        assert_eq!(cfg.opts.rooms_db_file, Some(PathBuf::from("rooms.sqlite")));
        assert_eq!(cfg.opts.stats_db_file, Some(PathBuf::from("stats.sqlite")));
        assert_eq!(cfg.opts.tls, None);
        assert!(!cfg.opts.require_tls);
        assert_eq!(cfg.opts.port, 9001);
        assert_eq!(cfg.opts.max_connections, 256);
        assert_eq!(cfg.opts.max_per_ip, 32);
        assert!(cfg.opts.disable_chat);
        assert!(!cfg.opts.disable_ready);
    }

    #[test]
    fn env_tls_and_cli_overrides_work() {
        let p = prefix();
        let cfg = load_env(
            &["yucha-server", "--port", "7777"],
            &[
                (&format!("{p}SALT"), "s"),
                (&format!("{p}PORT"), "9001"),
                (&format!("{p}TLS"), "on"),
                (&format!("{p}REQUIRE_TLS"), "true"),
                (&format!("{p}ROOMS_DB_FILE"), "/custom/rooms.sqlite"),
                (&format!("{p}PERSISTENT"), "on"),
            ],
        )
        .unwrap();
        assert_eq!(cfg.opts.port, 7777);
        assert_eq!(cfg.opts.tls, Some(PathBuf::from("/tls")));
        assert!(cfg.opts.require_tls);
        assert_eq!(
            cfg.opts.rooms_db_file,
            Some(PathBuf::from("/custom/rooms.sqlite"))
        );

        let custom_tls = load_env(
            &["yucha-server"],
            &[(&format!("{p}SALT"), "s"), (&format!("{p}TLS"), "/certs")],
        )
        .unwrap();
        assert_eq!(custom_tls.opts.tls, Some(PathBuf::from("/certs")));
    }

    #[test]
    fn invalid_and_cross_channel_env_values_fail() {
        let p = prefix();
        let o = other_prefix();
        let mismatch = load_env(&["yucha-server"], &[(&format!("{o}ISOLATE_ROOMS"), "on")])
            .err()
            .unwrap();
        assert!(mismatch.to_string().contains("YS039"), "{mismatch}");

        let bad_bool = load_env(
            &["yucha-server"],
            &[
                (&format!("{p}SALT"), "s"),
                (&format!("{p}PERSISTENT"), "maybe"),
            ],
        )
        .err()
        .unwrap();
        assert!(bad_bool.to_string().contains("YS041"), "{bad_bool}");

        let req_tls = load_env(
            &["yucha-server"],
            &[
                (&format!("{p}SALT"), "s"),
                (&format!("{p}TLS"), "off"),
                (&format!("{p}REQUIRE_TLS"), "on"),
            ],
        )
        .err()
        .unwrap();
        assert!(req_tls.to_string().contains("YS041"), "{req_tls}");

        let conflict_ip = load_env(
            &["yucha-server"],
            &[
                (&format!("{p}SALT"), "s"),
                (&format!("{p}IPV4_ONLY"), "on"),
                (&format!("{p}IPV6_ONLY"), "on"),
            ],
        )
        .err()
        .unwrap();
        assert!(conflict_ip.to_string().contains("YS041"), "{conflict_ip}");

        let conflict_motd = load_env(
            &["yucha-server"],
            &[
                (&format!("{p}SALT"), "s"),
                (&format!("{p}MOTD"), "hello"),
                (&format!("{p}MOTD_FILE"), "/tmp/motd.txt"),
            ],
        )
        .err()
        .unwrap();
        assert!(
            conflict_motd.to_string().contains("YS041"),
            "{conflict_motd}"
        );
    }

    #[test]
    fn controller_password_and_managed_names_validate() {
        assert!(valid_controller_password("AB-123-456"));
        assert!(!valid_controller_password("ab-123-456"));
        assert!(!valid_controller_password("AB-123-4567"));
        assert_eq!(
            managed("+Movie:ABCDEF123456"),
            Some(("Movie", "ABCDEF123456"))
        );
        assert_eq!(managed("+Movie:short"), None);
    }
}
