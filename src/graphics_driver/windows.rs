//! Windows: NVIDIA, AMD and Intel drivers carry the date they were made, so a driver is old when it is
//! more than about six months behind the clock. Only a vendor whose GPU Vulkan reports is looked at.
#![cfg_attr(not(windows), allow(dead_code))]
use super::{Gpu, Report, Step};
use crate::i18n;
use chrono::{Duration, NaiveDate};

const OLD_AFTER_DAYS: i64 = 183;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vendor {
    Nvidia,
    Amd,
    Intel,
}

impl Vendor {
    fn from_pci(id: u32) -> Option<Self> {
        match id {
            0x10de => Some(Self::Nvidia),
            0x1002 | 0x1022 => Some(Self::Amd),
            0x8086 => Some(Self::Intel),
            _ => None,
        }
    }

    /// The driver's provider as Windows records it: "NVIDIA", "Advanced Micro Devices, Inc.", "Intel Corporation".
    /// Microsoft's own basic display driver is nobody's to update.
    fn from_provider(text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        if text.contains("nvidia") {
            Some(Self::Nvidia)
        } else if text.contains("advanced micro devices")
            || text.split_whitespace().any(|w| w == "amd" || w == "ati")
        {
            Some(Self::Amd)
        } else if text.contains("intel") {
            Some(Self::Intel)
        } else {
            None
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Adapter {
    vendor: Vendor,
    /// The PCI device this driver was installed for, when the registry says.
    device: Option<u32>,
    date: NaiveDate,
}

/// Windows writes a driver's date as month-day-year: "3-12-2025".
fn parse_date(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    ["%m-%d-%Y", "%m/%d/%Y"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
}

/// The PCI device of a hardware id: "PCI\\VEN_10DE&DEV_2684&SUBSYS_..." is 0x2684.
fn parse_device(id: &str) -> Option<u32> {
    let id = id.to_lowercase();
    let hex = id.split("dev_").nth(1)?.get(..4)?;
    u32::from_str_radix(hex, 16).ok()
}

/// The first of the GPUs in use, by vendor and device, whose driver is old and not dismissed. A driver left
/// behind by a card that was replaced is a different device, so it is never looked at.
fn offer(
    gpus: &[Gpu],
    adapters: &[Adapter],
    today: NaiveDate,
    dismissed: &[&str],
) -> Option<Adapter> {
    gpus.iter().find_map(|gpu| {
        let vendor = Vendor::from_pci(gpu.vendor)?;
        // The adapter installed for this very device; one with no device recorded stands for any of its vendor.
        let newest = adapters
            .iter()
            .filter(|a| a.vendor == vendor && a.device.is_none_or(|d| d == gpu.device))
            .max_by_key(|a| a.date)?;
        (today - newest.date > Duration::days(OLD_AFTER_DAYS)
            && !dismissed.contains(&key(newest).as_str()))
        .then_some(*newest)
    })
}

fn key(adapter: &Adapter) -> String {
    format!("{} {}", adapter.vendor.label().to_lowercase(), adapter.date)
}

fn steps(vendor: Vendor) -> Vec<Step> {
    let (note, link) = match vendor {
        Vendor::Nvidia => (
            i18n::key(
                "Open the NVIDIA app, choose Drivers, and install the newest one. Then restart your PC.",
            ),
            "https://www.nvidia.com/en-us/drivers/",
        ),
        Vendor::Amd => (
            i18n::key(
                "Open AMD Software: Adrenalin Edition, check for updates, and install the newest driver. Then restart your PC.",
            ),
            "https://www.amd.com/en/support/download/drivers.html",
        ),
        Vendor::Intel => (
            i18n::key(
                "Open Intel Driver & Support Assistant and install the newest graphics driver. Then restart your PC.",
            ),
            "https://www.intel.com/content/www/us/en/support/detect.html",
        ),
    };
    vec![
        Step {
            title: i18n::key("UPDATE YOUR DRIVER"),
            note,
            command: String::new(),
            undo: String::new(),
        },
        Step {
            title: i18n::key("OR DOWNLOAD IT YOURSELF"),
            note: i18n::key(
                "Download the newest driver for your graphics card from its maker's website, run it, then restart your PC.",
            ),
            command: link.to_owned(),
            undo: String::new(),
        },
    ]
}

/// The display adapters Windows has drivers for, one per installed driver.
#[cfg(windows)]
fn adapters() -> Vec<Adapter> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    #[cfg(debug_assertions)]
    if let Some(fake) = std::env::var_os("LONGSHOT_FAKE_GRAPHICS_DRIVER") {
        // "NVIDIA 2025-01-31".
        let fake = fake.to_string_lossy();
        let (vendor, date) = fake.split_once(' ').unwrap_or_default();
        return Vendor::from_provider(vendor)
            .zip(NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
            .map(|(vendor, date)| Adapter {
                vendor,
                device: None,
                date,
            })
            .into_iter()
            .collect();
    }
    const CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let Ok(class) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(CLASS) else {
        return Vec::new();
    };
    class
        .enum_keys()
        .flatten()
        .filter_map(|name| {
            let adapter = class.open_subkey(name).ok()?;
            let provider: String = adapter.get_value("ProviderName").ok()?;
            let date: String = adapter.get_value("DriverDate").ok()?;
            let device: Option<String> = adapter.get_value("MatchingDeviceId").ok();
            Some(Adapter {
                vendor: Vendor::from_provider(&provider)?,
                device: device.as_deref().and_then(parse_device),
                date: parse_date(&date)?,
            })
        })
        .collect()
}
#[cfg(not(windows))]
fn adapters() -> Vec<Adapter> {
    Vec::new()
}

pub(super) fn find(gpus: &[Gpu], today: NaiveDate, dismissed: &[&str]) -> Option<Report> {
    let adapter = offer(gpus, &adapters(), today, dismissed)?;
    Some(Report {
        name: format!("{} driver {}", adapter.vendor.label(), adapter.date),
        key: key(&adapter),
        system: sysinfo::System::long_os_version().unwrap_or_else(|_| "Windows".to_owned()),
        steps: steps(adapter.vendor),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }
    fn gpu(vendor: u32) -> Gpu {
        Gpu {
            vendor,
            device: 1,
            nvidia_proprietary: false,
            info: String::new(),
        }
    }
    fn adapter(vendor: Vendor, date: NaiveDate) -> Adapter {
        Adapter {
            vendor,
            device: None,
            date,
        }
    }

    #[test]
    fn reads_the_date_windows_writes() {
        assert_eq!(parse_date("3-12-2025"), Some(day(2025, 3, 12)));
        assert_eq!(parse_date("11-30-2025 "), Some(day(2025, 11, 30)));
        assert_eq!(parse_date("7/15/2025"), Some(day(2025, 7, 15)));
        assert_eq!(parse_date("2025-07-15"), None);
        assert_eq!(parse_date(""), None);
    }

    #[test]
    fn knows_the_vendors() {
        assert_eq!(Vendor::from_provider("NVIDIA"), Some(Vendor::Nvidia));
        assert_eq!(
            Vendor::from_provider("Advanced Micro Devices, Inc."),
            Some(Vendor::Amd)
        );
        assert_eq!(Vendor::from_provider("AMD"), Some(Vendor::Amd));
        assert_eq!(
            Vendor::from_provider("Intel Corporation"),
            Some(Vendor::Intel)
        );
        assert_eq!(Vendor::from_provider("Microsoft"), None);
        assert_eq!(Vendor::from_pci(0x10de), Some(Vendor::Nvidia));
        assert_eq!(Vendor::from_pci(0x1002), Some(Vendor::Amd));
        assert_eq!(Vendor::from_pci(0x8086), Some(Vendor::Intel));
        assert_eq!(Vendor::from_pci(0x10005), None);
    }

    #[test]
    fn a_driver_is_old_after_six_months() {
        let today = day(2026, 11, 30);
        let nvidia = [gpu(0x10de)];
        let offer =
            |date, dismissed| offer(&nvidia, &[adapter(Vendor::Nvidia, date)], today, dismissed);
        assert!(offer(day(2026, 6, 1), &[]).is_none(), "182 days");
        assert!(offer(day(2026, 5, 30), &[]).is_some(), "184 days");
        assert!(offer(day(2026, 8, 1), &[]).is_none());
        assert_eq!(
            offer(day(2026, 5, 1), &[]).map(|a| a.date),
            Some(day(2026, 5, 1))
        );
        assert!(offer(day(2024, 1, 1), &["nvidia 2024-01-01"]).is_none());
        // A newer old driver brings the banner back.
        assert!(offer(day(2024, 2, 1), &["nvidia 2024-01-01"]).is_some());
    }

    #[test]
    fn only_looks_at_the_gpus_in_use_and_their_newest_driver() {
        let today = day(2026, 11, 30);
        let adapters = [
            adapter(Vendor::Nvidia, day(2023, 1, 1)),
            adapter(Vendor::Nvidia, day(2026, 11, 1)),
            adapter(Vendor::Intel, day(2023, 1, 1)),
        ];
        // An old driver left behind by a card that was replaced does not count.
        assert!(offer(&[gpu(0x10de)], &adapters, today, &[]).is_none());
        // Nothing found, nothing said.
        assert!(offer(&[], &adapters, today, &[]).is_none());
        assert!(offer(&[gpu(0x1234)], &adapters, today, &[]).is_none());
        // The Intel GPU in use is the one reported.
        let old = offer(&[gpu(0x10de), gpu(0x8086)], &adapters, today, &[]).unwrap();
        assert_eq!(old.vendor, Vendor::Intel);
        assert_eq!(key(&old), "intel 2023-01-01");
        assert_eq!(steps(Vendor::Amd).len(), 2);
        assert!(steps(Vendor::Intel)[1].command.starts_with("https://"));
    }

    #[test]
    fn looks_at_the_driver_of_the_card_in_use() {
        let today = day(2026, 11, 30);
        let installed = |device, date| Adapter {
            vendor: Vendor::Nvidia,
            device: Some(device),
            date,
        };
        // The card in use (device 1) has an old driver; a newer one is left from a card that was replaced.
        let adapters = [
            installed(1, day(2024, 1, 1)),
            installed(2, day(2026, 11, 1)),
        ];
        assert_eq!(
            offer(&[gpu(0x10de)], &adapters, today, &[]).map(|a| a.date),
            Some(day(2024, 1, 1))
        );
        assert_eq!(
            parse_device("PCI\\VEN_10DE&DEV_2684&SUBSYS_1"),
            Some(0x2684)
        );
        assert_eq!(parse_device("pci\\ven_10de&dev_2684"), Some(0x2684));
        assert_eq!(parse_device("ACPI\\X"), None);
    }
}
