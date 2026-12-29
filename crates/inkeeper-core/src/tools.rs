//! Installs the programs that packing and unpacking on a server need, with the package manager that
//! is there.

use crate::{admin, connection::Connection};

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// `sudo` wants the password of the user.
    PasswordNeeded,
    PasswordWrong,
    /// There is no `sudo`, or the user may not use it.
    NoAdmin,
    /// None of the package managers that are known here, or none of the packages.
    NotAvailable,
    /// With what the package manager has said.
    Other(String),
    Gone(String),
}

/// Names of packages differ, so each is tried until one brings a program that does it.
const INSTALL: &str = r#"
export DEBIAN_FRONTEND=noninteractive
has() { command -v "$1" >/dev/null 2>&1; }
manager=
for one in apt-get dnf yum apk pacman zypper; do
  has $one && { manager=$one; break; }
done
[ -n "$manager" ] || exit 90
case $1 in
7z) works="7zz 7z 7za bsdtar" ;;
unrar) works="unrar unar bsdtar" ;;
*) works=$1 ;;
esac
case $manager-$1 in
apt-get-7z | zypper-7z) set -- 7zip p7zip-full ;;
apk-7z | pacman-7z) set -- 7zip p7zip ;;
*-7z) set -- 7zip p7zip bsdtar ;;
apt-get-unrar) set -- unrar unar libarchive-tools ;;
apk-unrar) set -- unrar libarchive-tools ;;
*-unrar) set -- unrar unar bsdtar ;;
apt-get-xz) set -- xz-utils ;;
pacman-python3) set -- python ;;
esac
works() {
  for one in $works; do has "$one" && return 0; done
  return 1
}
install() {
  case $manager in
  apt-get) apt-get -o DPkg::Lock::Timeout=60 install -y --no-install-recommends "$1" ;;
  apk) apk add "$1" ;;
  pacman) pacman -S --noconfirm --needed "$1" ;;
  zypper) zypper --non-interactive install "$1" ;;
  *) $manager install -y "$1" ;;
  esac
}
said=$(mktemp) || exit 1
trap 'rm -f "$said"' EXIT
for round in 1 2; do
  for package in "$@"; do
    install "$package" > "$said" 2>&1 && works && { echo installed; exit 0; }
  done
  # The lists of a new server are often empty.
  [ $round = 1 ] && case $manager in
  apt-get) apt-get -o DPkg::Lock::Timeout=60 update >/dev/null 2>&1 ;;
  apk) apk update >/dev/null 2>&1 ;;
  pacman) pacman -Sy --noconfirm >/dev/null 2>&1 ;;
  *) break ;;
  esac
done
tail -n 3 "$said" >&2
exit 91
"#;

/// Installs what `tool` stands for, as `extract` and `pack` name what they miss. Takes as long as the
/// package manager does.
pub async fn install(
    connection: &Connection,
    tool: &str,
    password: Option<&str>,
) -> Result<(), Failure> {
    let output = admin::run(connection, INSTALL, &[tool], password).await;
    let output = output.map_err(|failure| match failure {
        admin::Failure::PasswordNeeded => Failure::PasswordNeeded,
        admin::Failure::PasswordWrong => Failure::PasswordWrong,
        admin::Failure::NoAdmin => Failure::NoAdmin,
        admin::Failure::Other(reason) => Failure::Other(reason),
        admin::Failure::Gone(reason) => Failure::Gone(reason),
    })?;
    let said = String::from_utf8_lossy(&output.errors);
    let has = |part: &str| said.to_lowercase().contains(part);
    match output.status {
        Some(0) if output.out.windows(9).any(|part| part == b"installed") => Ok(()),
        Some(90) => Err(Failure::NotAvailable),
        Some(91) if has("unable to locate") || has("no match") || has("not found") => {
            Err(Failure::NotAvailable)
        }
        _ => Err(Failure::Other(said.trim().to_owned())),
    }
}
