use clap::Parser;
use md5::{Digest, Md5};
use sha2::Sha256;
use std::{
    env, fs, io,
    net::{Ipv4Addr, Ipv6Addr},
    path::PathBuf,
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

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(result, "{b:02x}").unwrap();
    }
    result
}

#[derive(Parser)]
#[command(name = title(), version = VERSION, about = "Playback synchronization for Yucha and Syncplay")]
pub struct Options {
    #[arg(long, default_value_t = 8999)]
    pub port: u16,
    #[arg(long, conflicts_with = "ipv6_only")]
    pub ipv4_only: bool,
    #[arg(long)]
    pub ipv6_only: bool,
    #[arg(long, default_value_t = Ipv4Addr::UNSPECIFIED)]
    pub interface_ipv4: Ipv4Addr,
    #[arg(long, default_value_t = Ipv6Addr::UNSPECIFIED)]
    pub interface_ipv6: Ipv6Addr,
    /// Directory with cert.pem, privkey.pem and optional chain.pem
    #[arg(long)]
    pub tls: Option<PathBuf>,
    /// Reject plaintext logins, including old clients without STARTTLS support
    #[arg(long, requires = "tls")]
    pub require_tls: bool,
    #[arg(long)]
    password: Option<String>,
    /// Secret salt for managed rooms. Keep stable across restarts
    #[arg(long)]
    salt: Option<String>,
    #[arg(long)]
    pub isolate_rooms: bool,
    #[arg(long)]
    pub disable_ready: bool,
    #[arg(long)]
    pub disable_chat: bool,
    #[arg(long, default_value_t = 150, value_parser = clap::value_parser!(u16).range(1..=2000))]
    pub max_chat_message_length: u16,
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u16).range(1..=64))]
    pub max_username_length: u16,
    #[arg(long)]
    motd_file: Option<PathBuf>,
    #[arg(long)]
    pub rooms_db_file: Option<PathBuf>,
    #[arg(long)]
    pub permanent_rooms_file: Option<PathBuf>,
    #[arg(long)]
    pub stats_db_file: Option<PathBuf>,
    /// Total open connections, including handshakes
    #[arg(long, default_value_t = 128, value_parser = clap::value_parser!(u16).range(1..=1024))]
    pub max_connections: u16,
    /// Per IPv4 address or IPv6 /64
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u16).range(1..=128))]
    pub max_per_ip: u16,
}

pub struct Config {
    pub opts: Options,
    password: Option<String>,
    pub salt: String,
    pub motd: String,
}

impl Config {
    pub fn load(mut opts: Options) -> io::Result<Self> {
        let (prefix, other) = if VERSION.contains('-') {
            ("YUCHA_DEV_", "YUCHA_")
        } else {
            ("YUCHA_", "YUCHA_DEV_")
        };
        if ["PASSWORD", "SALT"]
            .iter()
            .any(|name| env::var_os(format!("{other}{name}")).is_some())
        {
            return Err(io::Error::other(format!(
                "YS039 Server channel mismatch. Use {prefix}PASSWORD and {prefix}SALT with a dedicated data volume."
            )));
        }
        let secret = |name| match env::var(format!("{prefix}{name}")) {
            Ok(value) if value.is_empty() => Err(io::Error::other("YS040 Empty server secret")),
            Ok(value) => Ok(Some(value)),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(_) => Err(io::Error::other("YS002 Invalid secret encoding")),
        };
        let password = match opts.password.take() {
            Some(v) if v.is_empty() => return Err(io::Error::other("YS040 Empty server secret")),
            Some(v) => Some(v),
            None => secret("PASSWORD")?,
        }
        .map(|v| hex(&Md5::digest(v.as_bytes())));
        let salt = match match opts.salt.take() {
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
        let motd = opts
            .motd_file
            .as_ref()
            .map(fs::read_to_string)
            .transpose()
            .map_err(|_| io::Error::other("YS004 Cannot read MOTD"))?
            .unwrap_or_default();
        if motd.len() > 10_000 {
            return Err(io::Error::other("YS005 MOTD exceeds 10000 bytes"));
        }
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

    #[test]
    fn empty_cli_secrets_are_rejected() {
        let opts = Options::try_parse_from(["yucha-server", "--password", ""]).unwrap();
        let err = Config::load(opts).err().unwrap();
        assert!(err.to_string().contains("YS040"), "{err}");

        let opts = Options::try_parse_from(["yucha-server", "--salt", ""]).unwrap();
        let err = Config::load(opts).err().unwrap();
        assert!(err.to_string().contains("YS040"), "{err}");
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
