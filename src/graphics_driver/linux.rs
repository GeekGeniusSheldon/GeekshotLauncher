//! Linux: Mesa and NVIDIA's own driver, read from what the Vulkan loader hands the game.
//!
//! Mesa (AMD, Intel, Nouveau) is old after about six months. NVIDIA's own driver keeps its old
//! branches alive for older cards, so it is old only below the oldest branch NVIDIA still supports.
//! A dismissal is kept for that driver release only.
use super::{Gpu, Report, Step};
use crate::i18n;
use chrono::{Datelike, NaiveDate};
use std::collections::HashMap;

/// Mesa has made a release every three months (February, May, August, November) since 2025: 25.0, 25.1,
/// 25.2, 25.3, 26.0, and so on. A release this many behind the newest one expected today is "old".
const OLD_AFTER_RELEASES: i32 = 2;
/// NVIDIA's oldest long-term branch (supported into 2028, and the last for Maxwell, Pascal and Volta cards).
const NVIDIA_OLDEST_SUPPORTED: u32 = 580;
/// Branches up to here are the last for much older cards, which cannot move to a newer one.
const NVIDIA_LAST_LEGACY: u32 = 470;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    major: u32,
    minor: u32,
}

impl Version {
    /// "Mesa 25.0.7-0ubuntu0.24.04.2", "Mesa 25.1.0-devel (git-abc)" and "25.0" all read as 25.0.
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix("Mesa").unwrap_or(text).trim_start();
        let mut parts = text.splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?;
        let digits = minor
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(minor.len());
        Some(Self {
            major,
            minor: minor[..digits].parse().ok()?,
        })
    }

    fn label(self) -> String {
        format!("{}.{}", self.major, self.minor)
    }

    fn release(self) -> i32 {
        (self.major * 4 + self.minor.min(3)) as i32
    }

    /// The release a Mesa made on this day would carry: 26.0 from February 2026, 26.1 from May, and so on.
    fn newest_on(day: NaiveDate) -> i32 {
        let (year, quarter) = match day.month() {
            1 => (day.year() - 1, 3),
            month => (day.year(), (month as i32 - 2) / 3),
        };
        (year - 2000) * 4 + quarter
    }

    fn is_old_on(self, day: NaiveDate) -> bool {
        self.release() + OLD_AFTER_RELEASES < Self::newest_on(day)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Driver {
    Mesa(Version),
    Nvidia { branch: u32, version: String },
}

impl Driver {
    /// What a driver says of itself: "Mesa 25.0.7-0ubuntu0.24.04.2", or "570.153.02" for NVIDIA's own.
    fn from_report(info: &str, nvidia: bool) -> Option<Self> {
        if !nvidia {
            return info
                .starts_with("Mesa")
                .then(|| Version::parse(info))
                .flatten()
                .map(Self::Mesa);
        }
        let version = info.trim().to_owned();
        let branch = version.split('.').next()?.parse().ok()?;
        Some(Self::Nvidia { branch, version })
    }

    fn name(&self) -> String {
        match self {
            Self::Mesa(v) => format!("Mesa {}", v.label()),
            Self::Nvidia { version, .. } => format!("NVIDIA {version}"),
        }
    }

    /// What a dismissal remembers: the release.
    fn key(&self) -> String {
        match self {
            Self::Mesa(v) => format!("mesa {}", v.label()),
            Self::Nvidia { version, .. } => format!("nvidia {version}"),
        }
    }

    fn is_old_on(&self, day: NaiveDate) -> bool {
        match self {
            Self::Mesa(v) => v.is_old_on(day),
            Self::Nvidia { branch, .. } => {
                (NVIDIA_LAST_LEGACY + 1..NVIDIA_OLDEST_SUPPORTED).contains(branch)
            }
        }
    }
}

fn drivers(gpus: &[Gpu]) -> Vec<Driver> {
    let mut found = Vec::new();
    for gpu in gpus {
        if let Some(driver) = Driver::from_report(&gpu.info, gpu.nvidia_proprietary)
            && !found.contains(&driver)
        {
            found.push(driver);
        }
    }
    found
}

#[derive(Debug, PartialEq, Eq)]
enum Family {
    Arch,
    Fedora,
    Ubuntu,
    Debian,
    Suse {
        rolling: bool,
    },
    /// A system updated as a whole image (Silverblue, Bazzite and the like).
    Image,
    /// The launcher runs in Flatpak: Mesa comes from its runtime, not from the PC.
    Flatpak,
    Other,
}

#[derive(Debug)]
struct Os {
    name: String,
    family: Family,
    codename: String,
    steamos: bool,
}

impl Os {
    fn read() -> Self {
        // Debug builds can read another system's os-release, to see its instructions.
        #[cfg(debug_assertions)]
        if let Some(path) = std::env::var_os("LONGSHOT_FAKE_OS_RELEASE") {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            return Self::from_release(&text, false, false);
        }
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let sandboxed = std::path::Path::new("/.flatpak-info").exists();
        let image = std::path::Path::new("/run/ostree-booted").exists();
        Self::from_release(&text, sandboxed, image)
    }

    fn from_release(text: &str, sandboxed: bool, image: bool) -> Self {
        let fields: HashMap<_, _> = text
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                Some((
                    key.trim(),
                    value.trim().trim_matches(['"', '\'']).to_owned(),
                ))
            })
            .collect();
        let get = |key: &str| fields.get(key).cloned().unwrap_or_default();
        let id = get("ID").to_lowercase();
        let like = get("ID_LIKE").to_lowercase();
        let any = |names: &[&str]| {
            names
                .iter()
                .any(|n| id == *n || like.split_whitespace().any(|l| l == *n))
        };
        let family = if sandboxed {
            Family::Flatpak
        } else if image {
            Family::Image
        } else if any(&["arch"]) {
            Family::Arch
        } else if any(&["fedora", "rhel"]) {
            Family::Fedora
        } else if any(&["ubuntu"]) {
            Family::Ubuntu
        } else if any(&["debian"]) {
            Family::Debian
        } else if any(&["suse", "opensuse"]) {
            Family::Suse {
                rolling: id.contains("tumbleweed") || id.contains("slowroll"),
            }
        } else {
            Family::Other
        };
        let name = Some(get("PRETTY_NAME"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Linux".to_owned());
        Self {
            name,
            family,
            codename: get("VERSION_CODENAME"),
            steamos: id == "steamos",
        }
    }
}

fn steps(driver: &Driver, os: &Os) -> Vec<Step> {
    let nvidia = matches!(driver, Driver::Nvidia { .. });
    let update = |note, command: &str| Step {
        title: i18n::key("UPDATE YOUR SYSTEM"),
        note,
        command: command.to_owned(),
        undo: String::new(),
    };
    let newer = |command: String, undo: String| Step {
        title: i18n::key("STILL OLD? GET A NEWER DRIVER"),
        note: i18n::key(
            "Your system's own updates may stop at an older driver. This adds a source with newer builds that is not your system's own.",
        ),
        command,
        undo,
    };
    let usual =
        i18n::key("Install your system's updates, then restart your PC. That is usually enough.");
    let generic =
        i18n::key("Use your system's updater to install all updates, then restart your PC.");
    // NVIDIA's driver comes from the PC, which a Flatpak cannot update.
    let family = match os.family {
        Family::Flatpak if nvidia => &Family::Other,
        ref family => family,
    };
    match family {
        Family::Arch => vec![update(usual, "sudo pacman -Syu")],
        Family::Fedora => vec![update(usual, "sudo dnf upgrade --refresh")],
        Family::Suse { rolling: true } => vec![update(usual, "sudo zypper dup")],
        Family::Suse { rolling: false } => vec![update(usual, "sudo zypper up")],
        Family::Ubuntu if nvidia => vec![
            update(
                usual,
                "sudo apt update\nsudo apt full-upgrade\nsudo ubuntu-drivers install",
            ),
            newer(
                "sudo add-apt-repository ppa:graphics-drivers/ppa\nsudo apt update\nsudo ubuntu-drivers install".into(),
                "sudo apt install ppa-purge\nsudo ppa-purge ppa:graphics-drivers/ppa".into(),
            ),
        ],
        Family::Ubuntu => vec![
            update(usual, "sudo apt update\nsudo apt full-upgrade"),
            newer(
                "sudo add-apt-repository ppa:kisak/kisak-mesa\nsudo apt update\nsudo apt full-upgrade".into(),
                "sudo apt install ppa-purge\nsudo ppa-purge ppa:kisak/kisak-mesa".into(),
            ),
        ],
        Family::Debian => {
            let mut steps = vec![update(usual, "sudo apt update\nsudo apt full-upgrade")];
            // Testing and unstable have no backports: they are as new as Debian gets.
            if !os.codename.is_empty() && !matches!(os.codename.as_str(), "sid" | "forky")
            {
                let code = &os.codename;
                // NVIDIA's driver is not free software: it lives outside "main".
                let (components, packages) = if nvidia {
                    ("main contrib non-free non-free-firmware", "nvidia-driver")
                } else {
                    ("main", "mesa-vulkan-drivers libgl1-mesa-dri")
                };
                steps.push(newer(
                    format!(
                        "echo \"deb http://deb.debian.org/debian {code}-backports {components}\" | sudo tee /etc/apt/sources.list.d/longshot-backports.list\nsudo apt update\nsudo apt install -t {code}-backports {packages}"
                    ),
                    "sudo rm /etc/apt/sources.list.d/longshot-backports.list\nsudo apt update".into(),
                ));
            }
            steps
        }
        Family::Image => vec![update(
            i18n::key("Your system updates as a whole. Use its system updater, then restart your PC."),
            "",
        )],
        Family::Flatpak => vec![update(
            i18n::key("The launcher runs in Flatpak, which brings its own Mesa. Update it, then restart the launcher."),
            "flatpak update",
        )],
        Family::Other => vec![update(generic, "")],
    }
}

/// What to show, or `None` for nothing: no old driver, one the player already dismissed, or Valve's.
fn offer(found: Vec<Driver>, os: &Os, today: NaiveDate, dismissed: &[&str]) -> Option<Driver> {
    if os.steamos {
        return None;
    }
    found
        .into_iter()
        .find(|d| d.is_old_on(today) && !dismissed.contains(&d.key().as_str()))
}

pub(super) fn find(gpus: &[Gpu], today: NaiveDate, dismissed: &[&str]) -> Option<Report> {
    let os = Os::read();
    let driver = offer(drivers(gpus), &os, today, dismissed)?;
    Some(Report {
        name: driver.name(),
        key: driver.key(),
        steps: steps(&driver, &os),
        system: os.name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }
    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }
    fn os(release: &str) -> Os {
        Os::from_release(release, false, false)
    }

    #[test]
    fn reads_the_version_a_driver_reports() {
        assert_eq!(
            version("Mesa 25.0.7-0ubuntu0.24.04.2"),
            Version {
                major: 25,
                minor: 0
            }
        );
        assert_eq!(version("Mesa 25.1.0-devel (git-2a8b1c)").label(), "25.1");
        assert_eq!(version("24.2").label(), "24.2");
        assert_eq!(Version::parse("NVIDIA 570.1"), None);
        assert_eq!(Version::parse("Mesa"), None);
        assert_eq!(Version::parse(""), None);
    }

    #[test]
    fn a_mesa_is_old_after_six_months() {
        let today = day(2026, 11, 30);
        assert!(
            version("26.0").is_old_on(today),
            "February, nine months back"
        );
        assert!(
            !version("26.1").is_old_on(today),
            "May is within six and a half months"
        );
        assert!(!version("26.3").is_old_on(today));
        assert!(version("25.0.7").is_old_on(today));
        // The next release is due in February; January still counts as the November release.
        assert!(!version("25.3").is_old_on(day(2026, 1, 15)));
        assert!(version("25.0").is_old_on(day(2026, 1, 15)));
        assert!(!version("25.3").is_old_on(day(2026, 5, 6)));
        assert!(version("25.3").is_old_on(day(2026, 11, 30)));
        // A clock set far ahead cannot make a future Mesa old.
        assert!(!version("40.0").is_old_on(today));
    }

    fn mesa(text: &str) -> Driver {
        Driver::Mesa(version(text))
    }
    fn nvidia(text: &str) -> Driver {
        Driver::from_report(text, true).unwrap()
    }

    #[test]
    fn says_nothing_for_a_recent_dismissed_or_valves_driver() {
        let today = day(2026, 11, 30);
        let arch = os("ID=arch\n");
        let old = |found: Vec<Driver>, dismissed| offer(found, &arch, today, dismissed);
        assert_eq!(old(vec![], &[]), None);
        assert_eq!(old(vec![mesa("26.3")], &[]), None);
        assert_eq!(old(vec![mesa("25.0")], &[]), Some(mesa("25.0")));
        assert_eq!(old(vec![mesa("25.0")], &["mesa 25.0"]), None);
        // A newer old Mesa brings the banner back.
        assert_eq!(old(vec![mesa("25.1")], &["mesa 25.0"]), Some(mesa("25.1")));
        // Two GPUs: the one that is not dismissed is the one shown.
        assert_eq!(
            old(vec![mesa("25.0"), nvidia("570.153.02")], &["mesa 25.0"]),
            Some(nvidia("570.153.02"))
        );
        assert_eq!(
            offer(vec![mesa("25.0")], &os("ID=steamos\n"), today, &[]),
            None
        );
    }

    #[test]
    fn nvidia_is_old_only_below_the_oldest_supported_branch() {
        let today = day(2026, 11, 30);
        for old in ["495.46", "535.183.01", "570.153.02", "575.64"] {
            assert!(nvidia(old).is_old_on(today), "{old}");
        }
        // Long-term and newer branches, and the last ones for old cards, are left alone.
        for fine in [
            "580.65.06",
            "595.112.13",
            "620.70.10",
            "470.256.02",
            "390.157",
        ] {
            assert!(!nvidia(fine).is_old_on(today), "{fine}");
        }
        assert_eq!(nvidia("570.153.02").name(), "NVIDIA 570.153.02");
        assert_eq!(nvidia("570.153.02").key(), "nvidia 570.153.02");
        assert_eq!(Driver::from_report("not a version", true), None);
        // Another driver's report is not Mesa's.
        assert_eq!(Driver::from_report("570.1", false), None);
    }

    #[test]
    fn finds_the_distribution_family() {
        let family = |text: &str| os(text).family;
        assert_eq!(family("ID=ubuntu\nID_LIKE=debian\n"), Family::Ubuntu);
        assert_eq!(
            family("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Family::Ubuntu
        );
        assert_eq!(
            family("ID=pop\nID_LIKE=\"ubuntu debian\"\n"),
            Family::Ubuntu
        );
        assert_eq!(family("ID=debian\n"), Family::Debian);
        assert_eq!(family("ID=cachyos\nID_LIKE=arch\n"), Family::Arch);
        assert_eq!(
            family("ID=nobara\nID_LIKE=\"rhel centos fedora\"\n"),
            Family::Fedora
        );
        assert_eq!(
            family("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"),
            Family::Suse { rolling: true }
        );
        assert_eq!(
            family("ID=opensuse-leap\nID_LIKE=\"suse opensuse\"\n"),
            Family::Suse { rolling: false }
        );
        assert_eq!(family("ID=nixos\n"), Family::Other);
        assert_eq!(
            Os::from_release("ID=arch\n", true, false).family,
            Family::Flatpak
        );
        assert_eq!(
            Os::from_release("ID=fedora\n", false, true).family,
            Family::Image
        );
        assert_eq!(
            os("PRETTY_NAME=\"Ubuntu 24.04.2 LTS\"\n").name,
            "Ubuntu 24.04.2 LTS"
        );
        assert_eq!(os("").name, "Linux");
    }

    #[test]
    fn gives_the_easy_update_first_then_the_newer_source() {
        let ubuntu = steps(&mesa("24.0"), &os("ID=ubuntu\nVERSION_CODENAME=noble\n"));
        assert_eq!(ubuntu.len(), 2);
        assert!(
            ubuntu[0].command.contains("apt full-upgrade") && !ubuntu[0].command.contains("ppa")
        );
        assert!(ubuntu[1].command.contains("ppa:kisak/kisak-mesa"));
        assert!(ubuntu[1].undo.contains("ppa-purge"));

        let debian = steps(&mesa("24.0"), &os("ID=debian\nVERSION_CODENAME=bookworm\n"));
        assert_eq!(debian.len(), 2);
        assert!(debian[1].command.contains("bookworm-backports"));
        assert_eq!(
            steps(&mesa("24.0"), &os("ID=debian\nVERSION_CODENAME=trixie\n")).len(),
            2
        );
        assert!(debian[1].command.contains("longshot-backports.list"));
        // Testing, unstable and a system with no codename have no backports to point to.
        assert_eq!(
            steps(&mesa("24.0"), &os("ID=debian\nVERSION_CODENAME=forky\n")).len(),
            1
        );
        assert_eq!(steps(&mesa("24.0"), &os("ID=debian\n")).len(), 1);

        for release in [
            "ID=arch\n",
            "ID=fedora\n",
            "ID=opensuse-tumbleweed\n",
            "ID=nixos\n",
        ] {
            assert_eq!(steps(&mesa("24.0"), &os(release)).len(), 1, "{release}");
        }
        assert_eq!(
            steps(&mesa("24.0"), &os("ID=arch\n"))[0].command,
            "sudo pacman -Syu"
        );
    }

    #[test]
    fn nvidia_gets_its_own_commands() {
        let ubuntu = steps(&nvidia("570.1"), &os("ID=ubuntu\n"));
        assert!(ubuntu[0].command.contains("ubuntu-drivers install"));
        assert!(ubuntu[1].command.contains("ppa:graphics-drivers/ppa"));
        let debian = steps(
            &nvidia("570.1"),
            &os("ID=debian\nVERSION_CODENAME=bookworm\n"),
        );
        assert!(
            debian[1]
                .command
                .contains("bookworm-backports nvidia-driver")
        );
        // NVIDIA's driver is outside Debian's "main".
        assert!(debian[1].command.contains("non-free"));
        assert!(
            !steps(&mesa("24.0"), &os("ID=debian\nVERSION_CODENAME=bookworm\n"))[1]
                .command
                .contains("non-free")
        );
        // Another release of the same branch is a new thing to dismiss.
        assert_ne!(nvidia("535.183.01").key(), nvidia("535.216.01").key());
        // A Flatpak cannot update the PC's NVIDIA driver.
        let flatpak = Os::from_release("ID=arch\n", true, false);
        assert!(steps(&nvidia("570.1"), &flatpak)[0].command.is_empty());
        assert_eq!(steps(&mesa("24.0"), &flatpak)[0].command, "flatpak update");
    }
}
